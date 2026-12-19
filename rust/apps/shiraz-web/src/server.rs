// SPDX-License-Identifier: GPL-3.0-only
//! Minimal, bounded Tokio async HTTP/1.1 server implementing the 6 `shiraz-web` routes:
//!
//! 1. `GET /` — embedded Shiraz launcher HTML UI
//! 2. `POST /webrtc` — SDP offer/answer exchange (Origin-checked)
//! 3. `POST /upload` — bounded 256 MiB streaming multipart APK upload (Origin + CSRF + optional Bearer auth)
//! 4. `GET /logs` — latest run logs
//! 5. `GET /apps` — local APK library listing
//! 6. `POST /apps/{id}/run` — launch library APK (Origin + CSRF + optional Bearer auth)

use std::fs::{self, File};
use std::io::Write as _;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use sha2::{Digest, Sha256};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};

use crate::session::{
    AppState, MAX_APK_BYTES, MULTIPART_OVERHEAD_BYTES, ServerEvent, copy_bounded_apk,
    create_run_temp_dir, hex_lower, valid_apk,
};
use crate::webrtc::{self, WebRtcError};

const PAGE_HTML: &str = include_str!("page.html");
const MAX_HEADER_LINE_BYTES: usize = 16 * 1024;
const MAX_HEADERS: usize = 128;
const MAX_WEBRTC_BODY_BYTES: usize = 1 << 20;
const HEADER_READ_TIMEOUT: Duration = Duration::from_secs(15);

/// Parsed HTTP request head.
struct RequestHead {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
}

impl RequestHead {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

/// Run the HTTP/1.1 server until `shutdown` fires.
pub async fn serve(listener: TcpListener, state: Arc<AppState>) -> std::io::Result<()> {
    let mut shutdown = state.shutdown_receiver();
    loop {
        tokio::select! {
            _ = shutdown.changed() => break,
            accepted = listener.accept() => {
                let (stream, _) = accepted?;
                let st = Arc::clone(&state);
                tokio::spawn(async move {
                    let _ = handle_connection(stream, st).await;
                });
            }
        }
    }
    Ok(())
}

async fn handle_connection(stream: TcpStream, state: Arc<AppState>) -> std::io::Result<()> {
    let _ = stream.set_nodelay(true);
    let (read_half, mut write_half) = stream.into_split();
    let mut reader = BufReader::with_capacity(64 * 1024, read_half);

    let head = match tokio::time::timeout(HEADER_READ_TIMEOUT, read_request_head(&mut reader)).await
    {
        Ok(Ok(Some(h))) => h,
        Ok(Ok(None)) => return Ok(()),
        Ok(Err((code, msg))) => {
            return write_text_response(&mut write_half, code, msg, &[]).await;
        }
        Err(_) => {
            return write_text_response(&mut write_half, 408, "request timeout\n", &[]).await;
        }
    };

    if head
        .header("expect")
        .is_some_and(|v| v.eq_ignore_ascii_case("100-continue"))
    {
        write_half
            .write_all(b"HTTP/1.1 100 Continue\r\n\r\n")
            .await?;
    }

    let path = head.path.as_str();
    let method = head.method.as_str();

    if path == "/" {
        if method != "GET" && method != "HEAD" {
            return write_text_response(
                &mut write_half,
                405,
                "GET required\n",
                &[("Allow", "GET, HEAD")],
            )
            .await;
        }
        let body = if method == "HEAD" { "" } else { PAGE_HTML };
        return write_response(
            &mut write_half,
            200,
            "text/html; charset=utf-8",
            body.as_bytes(),
            &[("Cache-Control", "no-store")],
        )
        .await;
    }

    if path == "/webrtc" {
        if method != "POST" {
            return write_text_response(
                &mut write_half,
                405,
                "POST required\n",
                &[("Allow", "POST")],
            )
            .await;
        }
        if !check_origin(&head) {
            return write_text_response(&mut write_half, 403, "invalid origin\n", &[]).await;
        }
        let body = match read_bounded_body(&mut reader, &head, MAX_WEBRTC_BODY_BYTES).await {
            Ok(b) => b,
            Err((code, msg)) => return write_text_response(&mut write_half, code, msg, &[]).await,
        };
        return match webrtc::handle_offer(state, &body).await {
            Ok(answer) => {
                write_response(
                    &mut write_half,
                    200,
                    "application/json",
                    &answer,
                    &[("Cache-Control", "no-store")],
                )
                .await
            }
            Err(WebRtcError::InvalidOffer(msg)) => {
                write_text_response(&mut write_half, 400, &format!("{msg}\n"), &[]).await
            }
            Err(WebRtcError::Internal(msg)) => {
                write_text_response(&mut write_half, 500, &format!("{msg}\n"), &[]).await
            }
        };
    }

    if path == "/upload" {
        if method != "POST" {
            return write_text_response(
                &mut write_half,
                405,
                "POST required\n",
                &[("Allow", "POST")],
            )
            .await;
        }
        if !check_origin(&head) {
            return write_text_response(&mut write_half, 403, "invalid origin\n", &[]).await;
        }
        if !check_launch_header(&head) {
            return write_text_response(&mut write_half, 403, "launcher request required\n", &[])
                .await;
        }
        if !state.verify_bearer_token(head.header("authorization")) {
            return write_text_response(
                &mut write_half,
                401,
                "unauthorized\n",
                &[("WWW-Authenticate", "Bearer")],
            )
            .await;
        }
        return handle_upload(&mut reader, &mut write_half, &head, state).await;
    }

    if path == "/logs" {
        if method != "GET" {
            return write_text_response(
                &mut write_half,
                405,
                "GET required\n",
                &[("Allow", "GET")],
            )
            .await;
        }
        return match state.read_saved_logs() {
            Some(logs) => {
                write_response(
                    &mut write_half,
                    200,
                    "text/plain; charset=utf-8",
                    logs.as_bytes(),
                    &[("Cache-Control", "no-store")],
                )
                .await
            }
            None => write_text_response(&mut write_half, 404, "no run logs yet\n", &[]).await,
        };
    }

    if path == "/apps" {
        if method != "GET" {
            return write_text_response(
                &mut write_half,
                405,
                "GET required\n",
                &[("Allow", "GET")],
            )
            .await;
        }
        let apps = state.list_apps();
        let json = serde_json::to_vec(&apps).unwrap_or_else(|_| b"[]".to_vec());
        return write_response(
            &mut write_half,
            200,
            "application/json",
            &json,
            &[("Cache-Control", "no-store")],
        )
        .await;
    }

    if let Some(id) = path
        .strip_prefix("/apps/")
        .and_then(|rest| rest.strip_suffix("/run"))
        && !id.is_empty()
        && !id.contains('/')
    {
        if method != "POST" {
            return write_text_response(
                &mut write_half,
                405,
                "POST required\n",
                &[("Allow", "POST")],
            )
            .await;
        }
        if !check_origin(&head) {
            return write_text_response(&mut write_half, 403, "invalid origin\n", &[]).await;
        }
        if !check_launch_header(&head) {
            return write_text_response(&mut write_half, 403, "launcher request required\n", &[])
                .await;
        }
        if !state.verify_bearer_token(head.header("authorization")) {
            return write_text_response(
                &mut write_half,
                401,
                "unauthorized\n",
                &[("WWW-Authenticate", "Bearer")],
            )
            .await;
        }
        return handle_launch_library(&mut write_half, id, state).await;
    }

    write_text_response(&mut write_half, 404, "not found\n", &[]).await
}

fn check_origin(head: &RequestHead) -> bool {
    let Some(host) = head.header("host") else {
        return false;
    };
    let Some(origin) = head.header("origin") else {
        return false;
    };
    origin == format!("http://{host}") || origin == format!("https://{host}")
}

fn check_launch_header(head: &RequestHead) -> bool {
    head.header("x-shiraz-launch") == Some("1")
}

async fn handle_launch_library<W: AsyncWriteExt + Unpin>(
    writer: &mut W,
    id: &str,
    state: Arc<AppState>,
) -> std::io::Result<()> {
    let Some(selected) = state.list_apps().into_iter().find(|a| a.id == id) else {
        return write_text_response(writer, 404, "not found\n", &[]).await;
    };
    if !selected.available {
        return write_text_response(
            writer,
            404,
            "APK missing: build the API probe or run make compatibility-apks\n",
            &[],
        )
        .await;
    }
    let reservation = match state.reserve_run() {
        Ok(r) => r,
        Err(msg) => return write_text_response(writer, 409, &format!("{msg}\n"), &[]).await,
    };

    let dir = match create_run_temp_dir(&state.root, "web-library-") {
        Ok(d) => d,
        Err(e) => return write_text_response(writer, 500, &format!("{e}\n"), &[]).await,
    };
    let source_path = state.root.join(&selected.file);
    let source = match File::open(&source_path) {
        Ok(f) => f,
        Err(e) => {
            let _ = fs::remove_dir_all(&dir);
            return write_text_response(writer, 500, &format!("{e}\n"), &[]).await;
        }
    };
    let apk_path = dir.join("app.apk");
    let (_, digest) = match copy_bounded_apk(source, &apk_path) {
        Ok(res) => res,
        Err(msg) => {
            let _ = fs::remove_dir_all(&dir);
            return write_text_response(
                writer,
                400,
                &format!("unable to copy bounded APK: {msg}\n"),
                &[],
            )
            .await;
        }
    };
    if let Err(msg) = valid_apk(&apk_path) {
        let _ = fs::remove_dir_all(&dir);
        return write_text_response(writer, 400, &format!("invalid APK: {msg}\n"), &[]).await;
    }

    match state.accept_run(reservation, dir, apk_path, selected.name, digest) {
        Ok(()) => {
            let body = ServerEvent::new("status", "APK accepted").to_json();
            write_response(writer, 202, "application/json", body.as_bytes(), &[]).await
        }
        Err(msg) => write_text_response(writer, 503, &format!("{msg}\n"), &[]).await,
    }
}

async fn handle_upload<R: AsyncRead + Unpin, W: AsyncWriteExt + Unpin>(
    reader: &mut BufReader<R>,
    writer: &mut W,
    head: &RequestHead,
    state: Arc<AppState>,
) -> std::io::Result<()> {
    let max_total = MAX_APK_BYTES + MULTIPART_OVERHEAD_BYTES;
    if let Some(cl_raw) = head.header("content-length") {
        let Ok(cl) = cl_raw.trim().parse::<u64>() else {
            return write_text_response(writer, 400, "invalid Content-Length\n", &[]).await;
        };
        if cl > max_total {
            return write_text_response(writer, 413, "APK exceeds 256 MiB limit\n", &[]).await;
        }
    }

    let Some(content_type) = head.header("content-type") else {
        return write_text_response(writer, 400, "invalid multipart upload\n", &[]).await;
    };
    let Some(boundary) = parse_multipart_boundary(content_type) else {
        return write_text_response(writer, 400, "invalid multipart upload\n", &[]).await;
    };

    let reservation = match state.reserve_run() {
        Ok(r) => r,
        Err(msg) => return write_text_response(writer, 409, &format!("{msg}\n"), &[]).await,
    };

    let dir = match create_run_temp_dir(&state.root, "web-apk-") {
        Ok(d) => d,
        Err(e) => return write_text_response(writer, 500, &format!("{e}\n"), &[]).await,
    };
    let apk_path = dir.join("upload.apk");

    let content_length = head
        .header("content-length")
        .and_then(|v| v.trim().parse::<u64>().ok());

    let parsed = match content_length {
        Some(cl) => {
            let limited = reader.take(cl);
            let mut limited_buf = BufReader::new(limited);
            stream_multipart_apk(&mut limited_buf, &boundary, &apk_path, MAX_APK_BYTES).await
        }
        None => {
            let chunked = match read_bounded_body(reader, head, max_total as usize).await {
                Ok(bytes) => bytes,
                Err((code, msg)) => {
                    let _ = fs::remove_dir_all(&dir);
                    return write_text_response(writer, code, msg, &[]).await;
                }
            };
            let mut cursor = BufReader::new(std::io::Cursor::new(chunked));
            stream_multipart_apk(&mut cursor, &boundary, &apk_path, MAX_APK_BYTES).await
        }
    };

    let (filename, digest) = match parsed {
        Ok(res) => res,
        Err((code, msg)) => {
            let _ = fs::remove_dir_all(&dir);
            return write_text_response(writer, code, &format!("{msg}\n"), &[]).await;
        }
    };

    if let Err(msg) = valid_apk(&apk_path) {
        let _ = fs::remove_dir_all(&dir);
        return write_text_response(writer, 400, &format!("invalid APK: {msg}\n"), &[]).await;
    }

    match state.accept_run(reservation, dir, apk_path, filename, digest) {
        Ok(()) => {
            let body = ServerEvent::new("status", "APK accepted").to_json();
            write_response(writer, 202, "application/json", body.as_bytes(), &[]).await
        }
        Err(msg) => write_text_response(writer, 503, &format!("{msg}\n"), &[]).await,
    }
}

fn parse_multipart_boundary(content_type: &str) -> Option<String> {
    let mut parts = content_type.split(';');
    let mime = parts.next()?.trim();
    if !mime.eq_ignore_ascii_case("multipart/form-data") {
        return None;
    }
    for param in parts {
        let param = param.trim();
        if let Some(val) = param
            .strip_prefix("boundary=")
            .or_else(|| param.strip_prefix("BOUNDARY="))
        {
            let trimmed = val.trim().trim_matches('"');
            if !trimmed.is_empty() && trimmed.len() <= 200 {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

fn parse_content_disposition(value: &str) -> (Option<String>, Option<String>) {
    let mut name = None;
    let mut filename = None;
    for part in value.split(';').skip(1) {
        let part = part.trim();
        if let Some(v) = part.strip_prefix("name=") {
            name = Some(v.trim().trim_matches('"').to_string());
        } else if let Some(v) = part.strip_prefix("filename=") {
            filename = Some(v.trim().trim_matches('"').to_string());
        }
    }
    (name, filename)
}

/// Stream a single `multipart/form-data` `"apk"` file part straight to `dest_path`.
async fn stream_multipart_apk<R: AsyncRead + Unpin>(
    reader: &mut BufReader<R>,
    boundary: &str,
    dest_path: &Path,
    max_apk_bytes: u64,
) -> Result<(String, String), (u16, &'static str)> {
    let open_delim = format!("--{boundary}");
    let close_delim = format!("--{boundary}--");
    let next_delim = format!("\r\n--{boundary}");

    // Read preamble up to first boundary line.
    let mut line = String::new();
    let mut preamble_bytes = 0usize;
    loop {
        line.clear();
        let n = reader
            .read_line(&mut line)
            .await
            .map_err(|_| (400, "invalid multipart upload"))?;
        if n == 0 {
            return Err((400, "missing APK"));
        }
        preamble_bytes += n;
        if preamble_bytes > 64 * 1024 {
            return Err((400, "invalid multipart upload"));
        }
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed == close_delim {
            return Err((400, "missing APK"));
        }
        if trimmed == open_delim {
            break;
        }
    }

    // Read first part headers.
    let mut disposition = None;
    let mut header_count = 0usize;
    loop {
        line.clear();
        let n = reader
            .read_line(&mut line)
            .await
            .map_err(|_| (400, "invalid multipart upload"))?;
        if n == 0 {
            return Err((400, "invalid multipart upload"));
        }
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            break;
        }
        header_count += 1;
        if header_count > 32 || line.len() > 8 * 1024 {
            return Err((400, "invalid multipart upload"));
        }
        if let Some((k, v)) = trimmed.split_once(':')
            && k.trim().eq_ignore_ascii_case("content-disposition")
        {
            disposition = Some(v.trim().to_string());
        }
    }

    let Some(disp) = disposition else {
        return Err((400, "missing APK"));
    };
    let (field_name, raw_filename) = parse_content_disposition(&disp);
    if field_name.as_deref() != Some("apk") {
        return Err((400, "missing APK"));
    }
    let Some(raw_filename) = raw_filename else {
        return Err((400, "select an .apk file"));
    };
    let base_name = Path::new(&raw_filename)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_string();
    let is_apk = Path::new(&base_name)
        .extension()
        .and_then(|s| s.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("apk"));
    if !is_apk {
        return Err((400, "select an .apk file"));
    }

    // Stream part bytes into `dest_path` until `\r\n--<boundary>`.
    let mut out = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(dest_path)
        .map_err(|_| (500, "failed to create upload file"))?;
    let mut hasher = Sha256::new();
    let needle = next_delim.as_bytes();
    let mut pending: Vec<u8> = Vec::with_capacity(64 * 1024 + needle.len());
    let mut read_buf = [0u8; 64 * 1024];
    let mut written: u64 = 0;

    loop {
        if let Some(idx) = find_bytes(&pending, needle) {
            let chunk = &pending[..idx];
            written = written.saturating_add(chunk.len() as u64);
            if written > max_apk_bytes {
                return Err((413, "APK exceeds 256 MiB limit"));
            }
            out.write_all(chunk)
                .map_err(|_| (500, "failed to write upload file"))?;
            hasher.update(chunk);

            // Check trailer immediately after `\r\n--<boundary>`.
            let after_start = idx + needle.len();
            let mut trailer = pending[after_start..].to_vec();
            while trailer.len() < 2 {
                let mut tmp = [0u8; 2];
                let n = reader
                    .read(&mut tmp)
                    .await
                    .map_err(|_| (400, "invalid multipart upload"))?;
                if n == 0 {
                    break;
                }
                trailer.extend_from_slice(&tmp[..n]);
            }
            if !trailer.starts_with(b"--") {
                return Err((400, "upload must contain one APK"));
            }
            break;
        }

        // Flush all bytes that cannot be part of a split boundary delimiter.
        let keep = needle.len().saturating_sub(1);
        if pending.len() > keep {
            let flush_len = pending.len() - keep;
            let chunk = &pending[..flush_len];
            written = written.saturating_add(chunk.len() as u64);
            if written > max_apk_bytes {
                return Err((413, "APK exceeds 256 MiB limit"));
            }
            out.write_all(chunk)
                .map_err(|_| (500, "failed to write upload file"))?;
            hasher.update(chunk);
            pending.drain(..flush_len);
        }

        let n = reader
            .read(&mut read_buf)
            .await
            .map_err(|_| (400, "invalid multipart upload"))?;
        if n == 0 {
            return Err((400, "invalid multipart upload"));
        }
        pending.extend_from_slice(&read_buf[..n]);
    }

    if written == 0 {
        return Err((400, "invalid or oversized APK"));
    }
    Ok((base_name, hex_lower(&hasher.finalize())))
}

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

async fn read_request_head<R: AsyncRead + Unpin>(
    reader: &mut BufReader<R>,
) -> Result<Option<RequestHead>, (u16, &'static str)> {
    let mut line = String::new();
    let n = reader
        .read_line(&mut line)
        .await
        .map_err(|_| (400, "bad request\n"))?;
    if n == 0 {
        return Ok(None);
    }
    if line.len() > MAX_HEADER_LINE_BYTES {
        return Err((431, "request line too large\n"));
    }
    let req_line = line.trim_end_matches(['\r', '\n']);
    let mut parts = req_line.split_whitespace();
    let Some(method_str) = parts.next() else {
        return Err((400, "bad request\n"));
    };
    let Some(target) = parts.next() else {
        return Err((400, "bad request\n"));
    };
    let Some(version) = parts.next() else {
        return Err((400, "bad request\n"));
    };
    if !version.starts_with("HTTP/1.") {
        return Err((505, "HTTP version not supported\n"));
    }
    let method = method_str.to_string();
    let path = target.split('?').next().unwrap_or(target).to_string();

    let mut headers = Vec::new();
    loop {
        line.clear();
        let n = reader
            .read_line(&mut line)
            .await
            .map_err(|_| (400, "bad request\n"))?;
        if n == 0 {
            return Err((400, "unexpected EOF in headers\n"));
        }
        if line.len() > MAX_HEADER_LINE_BYTES {
            return Err((431, "header too large\n"));
        }
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            break;
        }
        if headers.len() >= MAX_HEADERS {
            return Err((431, "too many headers\n"));
        }
        let Some((name, value)) = trimmed.split_once(':') else {
            return Err((400, "malformed header\n"));
        };
        headers.push((name.trim().to_string(), value.trim().to_string()));
    }

    Ok(Some(RequestHead {
        method,
        path,
        headers,
    }))
}

async fn read_bounded_body<R: AsyncRead + Unpin>(
    reader: &mut BufReader<R>,
    head: &RequestHead,
    max_bytes: usize,
) -> Result<Vec<u8>, (u16, &'static str)> {
    if head
        .header("transfer-encoding")
        .is_some_and(|v| v.to_ascii_lowercase().contains("chunked"))
    {
        return read_chunked_body(reader, max_bytes).await;
    }
    let len: usize = match head.header("content-length") {
        Some(raw) => raw
            .trim()
            .parse()
            .map_err(|_| (400, "invalid Content-Length\n"))?,
        None => 0,
    };
    if len > max_bytes {
        return Err((413, "payload too large\n"));
    }
    let mut buf = vec![0u8; len];
    reader
        .read_exact(&mut buf)
        .await
        .map_err(|_| (400, "incomplete request body\n"))?;
    Ok(buf)
}

async fn read_chunked_body<R: AsyncRead + Unpin>(
    reader: &mut BufReader<R>,
    max_bytes: usize,
) -> Result<Vec<u8>, (u16, &'static str)> {
    let mut out = Vec::new();
    let mut line = String::new();
    loop {
        line.clear();
        let n = reader
            .read_line(&mut line)
            .await
            .map_err(|_| (400, "invalid chunked body\n"))?;
        if n == 0 {
            return Err((400, "incomplete chunked body\n"));
        }
        let size_str = line
            .trim_end_matches(['\r', '\n'])
            .split(';')
            .next()
            .unwrap_or("")
            .trim();
        let size =
            usize::from_str_radix(size_str, 16).map_err(|_| (400, "invalid chunk size\n"))?;
        if size == 0 {
            line.clear();
            let _ = reader.read_line(&mut line).await;
            break;
        }
        if out.len().saturating_add(size) > max_bytes {
            return Err((413, "payload too large\n"));
        }
        let start = out.len();
        out.resize(start + size, 0);
        reader
            .read_exact(&mut out[start..])
            .await
            .map_err(|_| (400, "incomplete chunk data\n"))?;
        let mut crlf = [0u8; 2];
        reader
            .read_exact(&mut crlf)
            .await
            .map_err(|_| (400, "invalid chunk terminator\n"))?;
    }
    Ok(out)
}

fn reason_phrase(status: u16) -> &'static str {
    match status {
        200 => "OK",
        202 => "Accepted",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        408 => "Request Timeout",
        409 => "Conflict",
        413 => "Payload Too Large",
        431 => "Request Header Fields Too Large",
        500 => "Internal Server Error",
        503 => "Service Unavailable",
        505 => "HTTP Version Not Supported",
        _ => "Error",
    }
}

async fn write_text_response<W: AsyncWriteExt + Unpin>(
    writer: &mut W,
    status: u16,
    body: &str,
    extra_headers: &[(&str, &str)],
) -> std::io::Result<()> {
    write_response(
        writer,
        status,
        "text/plain; charset=utf-8",
        body.as_bytes(),
        extra_headers,
    )
    .await
}

async fn write_response<W: AsyncWriteExt + Unpin>(
    writer: &mut W,
    status: u16,
    content_type: &str,
    body: &[u8],
    extra_headers: &[(&str, &str)],
) -> std::io::Result<()> {
    let mut head = format!(
        "HTTP/1.1 {status} {}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n",
        reason_phrase(status),
        body.len()
    );
    for (k, v) in extra_headers {
        head.push_str(k);
        head.push_str(": ");
        head.push_str(v);
        head.push_str("\r\n");
    }
    head.push_str("\r\n");
    writer.write_all(head.as_bytes()).await?;
    if !body.is_empty() {
        writer.write_all(body).await?;
    }
    writer.flush().await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{IpAddr, Ipv4Addr, SocketAddr};

    struct TestServer {
        addr: SocketAddr,
        state: Arc<AppState>,
        _dir: tempfile::TempDir,
        handle: tokio::task::JoinHandle<()>,
    }

    impl TestServer {
        async fn start(token: Option<&str>, attach: bool) -> Self {
            let dir = tempfile::tempdir().unwrap();
            let attach_path = if attach {
                let p = dir.path().join("attach");
                fs::create_dir_all(&p).unwrap();
                Some(p)
            } else {
                None
            };
            let state = AppState::new(
                dir.path().to_path_buf(),
                attach_path,
                token.map(str::to_string),
                IpAddr::V4(Ipv4Addr::LOCALHOST),
            );
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let st = Arc::clone(&state);
            let handle = tokio::spawn(async move {
                let _ = serve(listener, st).await;
            });
            Self {
                addr,
                state,
                _dir: dir,
                handle,
            }
        }

        async fn raw_request(&self, raw: &[u8]) -> (u16, String) {
            let mut stream = TcpStream::connect(self.addr).await.unwrap();
            stream.write_all(raw).await.unwrap();
            stream.flush().await.unwrap();
            let mut buf = Vec::new();
            stream.read_to_end(&mut buf).await.unwrap();
            let text = String::from_utf8_lossy(&buf).into_owned();
            let status: u16 = text
                .lines()
                .next()
                .unwrap_or("")
                .split_whitespace()
                .nth(1)
                .unwrap_or("0")
                .parse()
                .unwrap_or(0);
            let body = text.split("\r\n\r\n").nth(1).unwrap_or("").to_string();
            (status, body)
        }

        fn request(
            &self,
            method: &str,
            path: &str,
            headers: &[(&str, &str)],
            body: &[u8],
        ) -> Vec<u8> {
            let mut req = format!(
                "{method} {path} HTTP/1.1\r\nHost: {}\r\nContent-Length: {}\r\n",
                self.addr,
                body.len()
            );
            for (k, v) in headers {
                req.push_str(&format!("{k}: {v}\r\n"));
            }
            req.push_str("\r\n");
            let mut out = req.into_bytes();
            out.extend_from_slice(body);
            out
        }
    }

    impl Drop for TestServer {
        fn drop(&mut self) {
            self.handle.abort();
        }
    }

    fn make_multipart(boundary: &str, filename: &str, content: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
        out.extend_from_slice(
            format!(
                "Content-Disposition: form-data; name=\"apk\"; filename=\"{filename}\"\r\nContent-Type: application/vnd.android.package-archive\r\n\r\n"
            )
            .as_bytes(),
        );
        out.extend_from_slice(content);
        out.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
        out
    }

    fn build_valid_apk_bytes() -> Vec<u8> {
        let mut buf = Vec::new();
        {
            let cursor = std::io::Cursor::new(&mut buf);
            let mut zip = zip::ZipWriter::new(cursor);
            let opts = zip::write::SimpleFileOptions::default();
            zip.start_file("AndroidManifest.xml", opts).unwrap();
            zip.write_all(b"manifest").unwrap();
            zip.start_file("classes.dex", opts).unwrap();
            zip.write_all(b"dex").unwrap();
            zip.finish().unwrap();
        }
        buf
    }

    #[tokio::test]
    async fn route_get_root_apps_logs_and_404_405() {
        let srv = TestServer::start(None, false).await;

        let (code, body) = srv.raw_request(&srv.request("GET", "/", &[], b"")).await;
        assert_eq!(code, 200);
        assert!(body.contains("Shiraz Launcher"));

        let (code, _) = srv.raw_request(&srv.request("POST", "/", &[], b"")).await;
        assert_eq!(code, 405);

        let (code, _) = srv
            .raw_request(&srv.request("GET", "/missing", &[], b""))
            .await;
        assert_eq!(code, 404);

        let (code, _) = srv
            .raw_request(&srv.request("GET", "/logs", &[], b""))
            .await;
        assert_eq!(code, 404);

        let (code, body) = srv
            .raw_request(&srv.request("GET", "/apps", &[], b""))
            .await;
        assert_eq!(code, 200);
        let apps: Vec<serde_json::Value> = serde_json::from_str(&body).unwrap();
        assert!(!apps.is_empty());
        assert_eq!(apps[0]["id"], "probe");

        let (code, _) = srv
            .raw_request(&srv.request("POST", "/apps", &[], b""))
            .await;
        assert_eq!(code, 405);

        let (code, _) = srv
            .raw_request(&srv.request("GET", "/webrtc", &[], b""))
            .await;
        assert_eq!(code, 405);

        let (code, _) = srv
            .raw_request(&srv.request("GET", "/upload", &[], b""))
            .await;
        assert_eq!(code, 405);

        let (code, _) = srv
            .raw_request(&srv.request("GET", "/apps/probe/run", &[], b""))
            .await;
        assert_eq!(code, 405);
    }

    #[tokio::test]
    async fn webrtc_enforces_origin_and_rejects_invalid_sdp() {
        let srv = TestServer::start(None, false).await;
        let payload = br#"{"type":"offer","sdp":"invalid"}"#;

        let (code, _) = srv
            .raw_request(&srv.request("POST", "/webrtc", &[], payload))
            .await;
        assert_eq!(code, 403);

        let (code, _) = srv
            .raw_request(&srv.request(
                "POST",
                "/webrtc",
                &[("Origin", "https://evil.example")],
                payload,
            ))
            .await;
        assert_eq!(code, 403);

        let origin = format!("http://{}", srv.addr);
        let (code, _) = srv
            .raw_request(&srv.request(
                "POST",
                "/webrtc",
                &[("Origin", &origin), ("Content-Type", "application/json")],
                payload,
            ))
            .await;
        assert_eq!(code, 400);

        let (code, _) = srv
            .raw_request(&srv.request(
                "POST",
                "/webrtc",
                &[("Origin", &origin), ("Content-Type", "application/json")],
                b"{not-json",
            ))
            .await;
        assert_eq!(code, 400);
    }

    #[tokio::test]
    async fn upload_and_launch_enforce_csrf_and_bearer_token() {
        let srv = TestServer::start(Some("topsecret"), false).await;
        let origin = format!("http://{}", srv.addr);
        let boundary = "shiraztest";
        let ct = format!("multipart/form-data; boundary={boundary}");
        let mp = make_multipart(boundary, "test.apk", &build_valid_apk_bytes());

        // Missing Origin -> 403
        let (code, _) = srv
            .raw_request(&srv.request("POST", "/upload", &[("Content-Type", &ct)], &mp))
            .await;
        assert_eq!(code, 403);

        // Wrong Origin -> 403
        let (code, _) = srv
            .raw_request(&srv.request(
                "POST",
                "/upload",
                &[
                    ("Origin", "http://evil.example"),
                    ("X-Shiraz-Launch", "1"),
                    ("Content-Type", &ct),
                ],
                &mp,
            ))
            .await;
        assert_eq!(code, 403);

        // Missing X-Shiraz-Launch: 1 -> 403
        let (code, _) = srv
            .raw_request(&srv.request(
                "POST",
                "/upload",
                &[
                    ("Origin", &origin),
                    ("Authorization", "Bearer topsecret"),
                    ("Content-Type", &ct),
                ],
                &mp,
            ))
            .await;
        assert_eq!(code, 403);

        // Missing Bearer token -> 401
        let (code, _) = srv
            .raw_request(&srv.request(
                "POST",
                "/upload",
                &[
                    ("Origin", &origin),
                    ("X-Shiraz-Launch", "1"),
                    ("Content-Type", &ct),
                ],
                &mp,
            ))
            .await;
        assert_eq!(code, 401);

        // Wrong Bearer token -> 401
        let (code, _) = srv
            .raw_request(&srv.request(
                "POST",
                "/upload",
                &[
                    ("Origin", &origin),
                    ("X-Shiraz-Launch", "1"),
                    ("Authorization", "Bearer wrong"),
                    ("Content-Type", &ct),
                ],
                &mp,
            ))
            .await;
        assert_eq!(code, 401);

        // Library launch: missing X-Shiraz-Launch -> 403
        let (code, _) = srv
            .raw_request(&srv.request(
                "POST",
                "/apps/probe/run",
                &[("Origin", &origin), ("Authorization", "Bearer topsecret")],
                b"",
            ))
            .await;
        assert_eq!(code, 403);

        // Library launch: wrong token -> 401
        let (code, _) = srv
            .raw_request(&srv.request(
                "POST",
                "/apps/probe/run",
                &[
                    ("Origin", &origin),
                    ("X-Shiraz-Launch", "1"),
                    ("Authorization", "Bearer nope"),
                ],
                b"",
            ))
            .await;
        assert_eq!(code, 401);

        // Library launch: valid auth, missing APK file -> 404
        let (code, _) = srv
            .raw_request(&srv.request(
                "POST",
                "/apps/probe/run",
                &[
                    ("Origin", &origin),
                    ("X-Shiraz-Launch", "1"),
                    ("Authorization", "Bearer topsecret"),
                ],
                b"",
            ))
            .await;
        assert_eq!(code, 404);
    }

    #[tokio::test]
    async fn upload_rejects_oversized_with_413_and_attach_with_409() {
        let srv = TestServer::start(None, false).await;
        let origin = format!("http://{}", srv.addr);
        let oversized = MAX_APK_BYTES + MULTIPART_OVERHEAD_BYTES + 1;
        let req = format!(
            "POST /upload HTTP/1.1\r\nHost: {}\r\nOrigin: {origin}\r\nX-Shiraz-Launch: 1\r\nContent-Type: multipart/form-data; boundary=b\r\nContent-Length: {oversized}\r\n\r\n",
            srv.addr
        );
        let (code, _) = srv.raw_request(req.as_bytes()).await;
        assert_eq!(code, 413);

        // Attach session disables uploads with 409.
        let attached = TestServer::start(None, true).await;
        let attached_origin = format!("http://{}", attached.addr);
        let mp = make_multipart("b", "app.apk", &build_valid_apk_bytes());
        let (code, _) = attached
            .raw_request(&attached.request(
                "POST",
                "/upload",
                &[
                    ("Origin", &attached_origin),
                    ("X-Shiraz-Launch", "1"),
                    ("Content-Type", "multipart/form-data; boundary=b"),
                ],
                &mp,
            ))
            .await;
        assert_eq!(code, 409);
    }

    #[tokio::test]
    async fn upload_valid_apk_is_accepted_and_logs_exist() {
        let srv = TestServer::start(Some("ok-token"), false).await;
        let origin = format!("http://{}", srv.addr);
        let mp = make_multipart("xyz", "demo.apk", &build_valid_apk_bytes());
        let (code, body) = srv
            .raw_request(&srv.request(
                "POST",
                "/upload",
                &[
                    ("Origin", &origin),
                    ("X-Shiraz-Launch", "1"),
                    ("Authorization", "Bearer ok-token"),
                    ("Content-Type", "multipart/form-data; boundary=xyz"),
                ],
                &mp,
            ))
            .await;
        assert_eq!(code, 202);
        assert!(body.contains("APK accepted"));

        // Verify GET /logs returns 200 before shutting down the listener.
        let (code, _) = srv
            .raw_request(&srv.request("GET", "/logs", &[], b""))
            .await;
        assert_eq!(code, 200);

        // Shut down cleanly so the spawned runner finishes promptly.
        srv.state.shutdown(Duration::from_secs(2)).await;
    }

    #[test]
    fn multipart_boundary_parser() {
        assert_eq!(
            parse_multipart_boundary("multipart/form-data; boundary=----abc123"),
            Some("----abc123".to_string())
        );
        assert_eq!(
            parse_multipart_boundary(r#"multipart/form-data; boundary="quoted""#),
            Some("quoted".to_string())
        );
        assert_eq!(parse_multipart_boundary("application/json"), None);
    }
}
