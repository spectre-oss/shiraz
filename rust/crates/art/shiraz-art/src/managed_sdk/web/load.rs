// SPDX-License-Identifier: GPL-3.0-only
//! A top-level WebView load is an AsyncTask in the app VM. Reuse Android's
//! existing URL handlers, proxy, trust store, worker limits and main Handler.
//! Never send HTML obtained from the network to the embedded script engine.
mod body;
mod certificate;
mod completion;
mod http;
mod request;
mod view;

use super::*;
use smali::smali_ops::SmaliRegister;
use smali::types::{CatchDirective, ObjectIdentifier, SmaliField, TryRange};

const TASK: &str = "Landroid/webkit/ShirazPageLoad;";
const FAILURE: &str = "Landroid/webkit/ShirazPageError;";
const ASYNC: &str = "Landroid/os/AsyncTask;";
const REQUEST: &str = "Landroid/webkit/WebResourceRequest;";
const RESPONSE: &str = "Landroid/webkit/WebResourceResponse;";
const ERROR: &str = "Landroid/webkit/WebResourceError;";
const MAP: &str = "Ljava/util/Map;";
const INPUT: &str = "Ljava/io/InputStream;";
const HTTP: &str = "Ljava/net/HttpURLConnection;";
const INIT: &str = "(Landroid/webkit/WebView;Ljava/lang/String;Ljava/util/Map;)V";
const FINISH: &str = "(Landroid/webkit/ShirazPageLoad;)V";
const DOCUMENT: &str = "(Ljava/lang/String;Ljava/lang/String;ZZ)V";
const READ: &str = "(Ljava/io/InputStream;Ljava/lang/String;Ljava/lang/String;)Ljava/lang/String;";
const CURRENT: &str = "shirazPageLoad";

pub(super) fn extend(class: &mut SmaliClass) -> Result<()> {
    view::extend(class)?;
    completion::extend(class);
    body::extend(class);
    certificate::extend(class);
    Ok(())
}

pub(super) fn classes() -> [SmaliClass; 2] {
    [request::task(), completion::failure()]
}

fn helper(name: &str, parent: &str) -> SmaliClass {
    SmaliClass {
        name: ObjectIdentifier::from_jni_type(name),
        modifiers: vec![Modifier::Final],
        super_class: ObjectIdentifier::from_jni_type(parent),
        implements: vec![],
        source: None,
        file_path: None,
        annotations: vec![],
        fields: vec![],
        methods: vec![],
    }
}

fn local_field(name: &str, ty: &str) -> SmaliField {
    let mut slot = field(name, ty, Modifier::Private);
    slot.modifiers.clear();
    slot
}

// The generated view and request are package peers. No new public
// WebView API is introduced to transfer the result between the two.
fn local_method(name: &str, sig: &str, locals: u32, ops: Vec<SmaliOp>) -> SmaliMethod {
    let mut m = implementation(name, sig, locals, ops);
    m.modifiers = vec![Modifier::Final];
    m
}

fn read_object(name: &str, ty: &str, dest: u16) -> SmaliOp {
    Op(IGetObject {
        dest: v(dest),
        object: p(0),
        field: member(TASK, name, ty),
    })
}
fn write_object(name: &str, ty: &str, src: SmaliRegister) -> SmaliOp {
    Op(IPutObject {
        src,
        object: p(0),
        field: member(TASK, name, ty),
    })
}
fn try_range(start: &str, end: &str) -> TryRange {
    TryRange {
        start: label(start),
        end: label(end),
    }
}
fn cleanup(start: &str, end: &str, handler: &str) -> SmaliOp {
    SmaliOp::Catch(CatchDirective::CatchAll {
        try_range: try_range(start, end),
        handler: label(handler),
    })
}
