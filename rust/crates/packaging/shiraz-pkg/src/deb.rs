// SPDX-License-Identifier: GPL-3.0-only
//! Pure-Rust Debian `.deb` (`!<arch>\n`) archive builder (`debian-binary`, `control.tar.gz`, `data.tar.gz`).

#[cfg(not(target_arch = "wasm32"))]
use std::path::Path;

use flate2::Compression;
use flate2::write::GzEncoder;
use serde::{Deserialize, Serialize};

use crate::{PkgError, Result, clean_relative_path};

/// Unix `ar` archive global magic header (`8` bytes).
pub const AR_MAGIC: &[u8; 8] = b"!<arch>\n";
/// Standard Debian package format version string.
pub const DEBIAN_BINARY_VERSION: &str = "2.0\n";
const AR_HEADER_LEN: usize = 60;

/// Additional file entry packaged into `data.tar.gz`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DebFile {
    pub path: String,
    pub mode: u32,
    pub content: Vec<u8>,
}

/// Configuration for building a Debian `.deb` package in pure Rust.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DebConfig {
    pub package: String,
    pub version: String,
    pub architecture: String,
    pub maintainer: String,
    pub section: String,
    pub priority: String,
    pub depends: String,
    pub description: String,
    pub binary_name: String,
    pub binary_bytes: Vec<u8>,
    pub extra_files: Vec<DebFile>,
    pub postinst: Option<String>,
    pub prerm: Option<String>,
    pub postrm: Option<String>,
    pub systemd_unit: Option<String>,
}

impl DebConfig {
    /// Create a minimal Debian package configuration matching Shiraz defaults.
    pub fn new(
        package: impl Into<String>,
        version: impl Into<String>,
        architecture: impl Into<String>,
        binary_name: impl Into<String>,
        binary_bytes: Vec<u8>,
    ) -> Self {
        Self {
            package: package.into(),
            version: version.into(),
            architecture: architecture.into(),
            maintainer: "SpectreOSS <https://github.com/spectre-oss/shiraz>".to_owned(),
            section: "misc".to_owned(),
            priority: "optional".to_owned(),
            depends: "adduser, libc6, systemd".to_owned(),
            description: "Experimental Shiraz Android APK web portal\n Bundled Shiraz runtime."
                .to_owned(),
            binary_name: binary_name.into(),
            binary_bytes,
            extra_files: Vec::new(),
            postinst: None,
            prerm: None,
            postrm: None,
            systemd_unit: None,
        }
    }
}

/// Default `DEBIAN/postinst` maintainer script matching `packaging/build_deb.py`.
pub fn default_postinst() -> &'static str {
    "#!/bin/sh\n\
     set -e\n\
     if ! getent passwd shiraz >/dev/null; then\n\
     \x20 adduser --system --group --home /opt/shiraz --no-create-home shiraz\n\
     fi\n\
     chown shiraz:shiraz /opt/shiraz /opt/shiraz/build\n\
     install -d -o shiraz -g shiraz -m 0700 /opt/shiraz/data /opt/shiraz/data/state /opt/shiraz/build/runs\n\
     if [ -d /run/systemd/system ]; then\n\
     \x20 systemctl daemon-reload\n\
     \x20 systemctl enable --now shiraz-web.service\n\
     fi\n"
}

/// Default `DEBIAN/prerm` maintainer script matching `packaging/build_deb.py`.
pub fn default_prerm() -> &'static str {
    "#!/bin/sh\n\
     set -e\n\
     if [ -d /run/systemd/system ]; then\n\
     \x20 systemctl stop shiraz-web.service || true\n\
     fi\n"
}

/// Default `DEBIAN/postrm` maintainer script matching `packaging/build_deb.py`.
pub fn default_postrm() -> &'static str {
    "#!/bin/sh\n\
     set -e\n\
     if [ -d /run/systemd/system ]; then systemctl daemon-reload; fi\n"
}

/// Default `lib/systemd/system/shiraz-web.service` unit template matching `packaging/build_deb.py`.
pub fn render_shiraz_web_service() -> &'static str {
    "[Unit]\n\
     Description=Shiraz APK web portal\n\
     After=network.target\n\
     \n\
     [Service]\n\
     Type=simple\n\
     User=shiraz\n\
     Group=shiraz\n\
     WorkingDirectory=/opt/shiraz\n\
     Environment=XDG_STATE_HOME=/opt/shiraz/data/state\n\
     ExecStart=/usr/bin/shiraz-web -listen 127.0.0.1:8080\n\
     Restart=on-failure\n\
     RestartSec=3\n\
     NoNewPrivileges=true\n\
     \n\
     [Install]\n\
     WantedBy=multi-user.target\n"
}

/// Validate Debian package metadata fields and render `DEBIAN/control`.
pub fn render_control(cfg: &DebConfig) -> Result<String> {
    if cfg.package.is_empty()
        || !cfg.package.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'+' | b'-' | b'.')
        })
    {
        return Err(PkgError::InvalidInput(format!(
            "invalid Debian package name: {}",
            cfg.package
        )));
    }
    if cfg.version.is_empty() || cfg.version.contains(['\n', '\r']) {
        return Err(PkgError::InvalidInput(format!(
            "invalid Debian version: {}",
            cfg.version
        )));
    }
    if cfg.architecture.is_empty() || cfg.architecture.contains(['\n', '\r', ' ']) {
        return Err(PkgError::InvalidInput(format!(
            "invalid Debian architecture: {}",
            cfg.architecture
        )));
    }
    let mut out = format!(
        "Package: {}\n\
         Version: {}\n\
         Section: {}\n\
         Priority: {}\n\
         Architecture: {}\n\
         Maintainer: {}\n",
        cfg.package, cfg.version, cfg.section, cfg.priority, cfg.architecture, cfg.maintainer
    );
    if !cfg.depends.is_empty() {
        out.push_str(&format!("Depends: {}\n", cfg.depends));
    }
    out.push_str(&format!("Description: {}\n", cfg.description));
    Ok(out)
}

/// Append a single Unix `ar` archive member header and 2-byte-aligned payload to `out`.
pub fn write_ar_member(out: &mut Vec<u8>, name: &str, content: &[u8], mtime: u64) -> Result<()> {
    if name.len() > 16 || name.contains('/') || name.is_empty() {
        return Err(PkgError::InvalidInput(format!(
            "invalid ar member name: {name}"
        )));
    }
    let header = format!(
        "{name:<16}{mtime:<12}{uid:<6}{gid:<6}{mode:<8}{size:<10}`\n",
        uid = 0,
        gid = 0,
        mode = "100644",
        size = content.len()
    );
    if header.len() != AR_HEADER_LEN {
        return Err(PkgError::InvalidArchive(format!(
            "ar member header length {} != {AR_HEADER_LEN}",
            header.len()
        )));
    }
    out.extend_from_slice(header.as_bytes());
    out.extend_from_slice(content);
    if content.len() % 2 == 1 {
        out.push(b'\n');
    }
    Ok(())
}

/// Parse all members from a Unix `ar` archive buffer (for verification and testing).
pub fn parse_ar_members(data: &[u8]) -> Result<Vec<(String, Vec<u8>)>> {
    if data.len() < AR_MAGIC.len() || &data[..AR_MAGIC.len()] != AR_MAGIC {
        return Err(PkgError::InvalidArchive(
            "missing ar magic header".to_owned(),
        ));
    }
    let mut members = Vec::new();
    let mut cursor = AR_MAGIC.len();
    while cursor < data.len() {
        let end = cursor
            .checked_add(AR_HEADER_LEN)
            .ok_or_else(|| PkgError::InvalidArchive("ar header offset overflow".to_owned()))?;
        if end > data.len() {
            return Err(PkgError::InvalidArchive(
                "truncated ar member header".to_owned(),
            ));
        }
        let header = &data[cursor..end];
        if &header[58..60] != b"`\n" {
            return Err(PkgError::InvalidArchive(
                "invalid ar header terminator".to_owned(),
            ));
        }
        let raw_name = std::str::from_utf8(&header[0..16])
            .map_err(|_| PkgError::InvalidArchive("non-UTF-8 ar member name".to_owned()))?;
        let name = raw_name.trim_end().trim_end_matches('/').to_owned();
        let raw_size = std::str::from_utf8(&header[48..58])
            .map_err(|_| PkgError::InvalidArchive("non-UTF-8 ar member size".to_owned()))?;
        let size = raw_size
            .trim()
            .parse::<usize>()
            .map_err(|_| PkgError::InvalidArchive(format!("invalid ar member size: {raw_size}")))?;
        let payload_end = end
            .checked_add(size)
            .ok_or_else(|| PkgError::InvalidArchive("ar member size overflow".to_owned()))?;
        if payload_end > data.len() {
            return Err(PkgError::InvalidArchive(format!(
                "truncated ar member payload: {name}"
            )));
        }
        members.push((name, data[end..payload_end].to_vec()));
        cursor = payload_end + (size % 2);
    }
    Ok(members)
}

fn build_tar_gz(entries: &[(&str, u32, &[u8])]) -> Result<Vec<u8>> {
    let encoder = GzEncoder::new(Vec::new(), Compression::default());
    let mut builder = tar::Builder::new(encoder);
    builder.mode(tar::HeaderMode::Deterministic);
    for (name, mode, data) in entries {
        let mut header = tar::Header::new_gnu();
        header.set_entry_type(tar::EntryType::Regular);
        header.set_size(data.len() as u64);
        header.set_mode(*mode);
        header.set_uid(0);
        header.set_gid(0);
        header.set_mtime(0);
        header.set_cksum();
        builder.append_data(&mut header, name, *data)?;
    }
    let encoder = builder.into_inner()?;
    Ok(encoder.finish()?)
}

/// Build a complete Debian `.deb` archive in memory (`wasm32`-safe).
pub fn build_deb_bytes(cfg: &DebConfig) -> Result<Vec<u8>> {
    let control = render_control(cfg)?;
    let postinst = cfg.postinst.as_deref().unwrap_or(default_postinst());
    let prerm = cfg.prerm.as_deref().unwrap_or(default_prerm());
    let postrm = cfg.postrm.as_deref().unwrap_or(default_postrm());

    let control_tar_gz = build_tar_gz(&[
        ("./control", 0o644, control.as_bytes()),
        ("./postinst", 0o755, postinst.as_bytes()),
        ("./prerm", 0o755, prerm.as_bytes()),
        ("./postrm", 0o755, postrm.as_bytes()),
    ])?;

    let bin_name = cfg.binary_name.trim_start_matches('/');
    if bin_name.is_empty() || bin_name.contains('/') {
        return Err(PkgError::InvalidInput(format!(
            "invalid binary basename: {}",
            cfg.binary_name
        )));
    }
    let bin_tar_path = format!("./usr/bin/{bin_name}");
    let mut data_owned: Vec<(String, u32, Vec<u8>)> =
        vec![(bin_tar_path, 0o755, cfg.binary_bytes.clone())];

    if let Some(unit) = &cfg.systemd_unit {
        data_owned.push((
            "./lib/systemd/system/shiraz-web.service".to_owned(),
            0o644,
            unit.as_bytes().to_vec(),
        ));
    }
    for file in &cfg.extra_files {
        let clean = clean_relative_path(&file.path)?;
        data_owned.push((format!("./{clean}"), file.mode, file.content.clone()));
    }
    let data_refs: Vec<(&str, u32, &[u8])> = data_owned
        .iter()
        .map(|(p, m, b)| (p.as_str(), *m, b.as_slice()))
        .collect();
    let data_tar_gz = build_tar_gz(&data_refs)?;

    let mut ar_out = Vec::with_capacity(
        AR_MAGIC.len()
            + 3 * AR_HEADER_LEN
            + DEBIAN_BINARY_VERSION.len()
            + control_tar_gz.len()
            + data_tar_gz.len()
            + 4,
    );
    ar_out.extend_from_slice(AR_MAGIC);
    write_ar_member(
        &mut ar_out,
        "debian-binary",
        DEBIAN_BINARY_VERSION.as_bytes(),
        0,
    )?;
    write_ar_member(&mut ar_out, "control.tar.gz", &control_tar_gz, 0)?;
    write_ar_member(&mut ar_out, "data.tar.gz", &data_tar_gz, 0)?;
    Ok(ar_out)
}

/// Build a Debian `.deb` archive and write it atomically to `output_path`.
#[cfg(not(target_arch = "wasm32"))]
pub fn build_deb_file(cfg: &DebConfig, output_path: &Path) -> Result<()> {
    let bytes = build_deb_bytes(cfg)?;
    if let Some(parent) = output_path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = output_path.with_extension("deb.tmp");
    std::fs::write(&tmp, &bytes)?;
    std::fs::rename(&tmp, output_path)?;
    Ok(())
}
