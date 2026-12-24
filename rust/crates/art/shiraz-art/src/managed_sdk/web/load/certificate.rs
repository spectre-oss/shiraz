// SPDX-License-Identifier: GPL-3.0-only
//! Report the leaf certificate of an established HTTPS connection. This
//! never supplies a verifier or a client key, and a certificate supplied
//! to the deprecated setter is for display only. Substitute documents
//! (including app interceptions) have no connection certificate.
use super::*;

pub(super) const CERT: &str = "Landroid/net/http/SslCertificate;";
pub(super) const PENDING: &str = "shirazPendingCertificate";
pub(super) const NAME: &str = "shirazCertificate";
const HTTPS: &str = "Ljavax/net/ssl/HttpsURLConnection;";
const X509: &str = "Ljava/security/cert/X509Certificate;";

pub(super) fn capture() -> SmaliMethod {
    let mut ops = vec![
        Op(InstanceOf {
            dest: v(0),
            src: p(1),
            class: HTTPS.into(),
        }),
        Op(IfEqz {
            reg: v(0),
            offset: label("end"),
        }),
        Op(CheckCast {
            dest: p(1),
            class: HTTPS.into(),
        }),
        virtual_call(
            HTTPS,
            "getServerCertificates",
            "()[Ljava/security/cert/Certificate;",
            &[p(1)],
        ),
        Op(MoveResultObject { dest: v(0) }),
        Op(IfEqz {
            reg: v(0),
            offset: label("end"),
        }),
        Op(ArrayLength {
            dest: v(1),
            array: v(0),
        }),
        Op(IfEqz {
            reg: v(1),
            offset: label("end"),
        }),
        Op(Const4 {
            dest: v(1),
            value: 0,
        }),
        Op(AGetObject {
            dest: v(0),
            array: v(0),
            index: v(1),
        }),
        Op(InstanceOf {
            dest: v(1),
            src: v(0),
            class: X509.into(),
        }),
        Op(IfEqz {
            reg: v(1),
            offset: label("end"),
        }),
        Op(CheckCast {
            dest: v(0),
            class: X509.into(),
        }),
    ];
    ops.extend(construct(
        v(1),
        CERT,
        "(Ljava/security/cert/X509Certificate;)V",
        &[v(0)],
    ));
    ops.extend([
        write_object(NAME, CERT, v(1)),
        Label(label("end")),
        Op(ReturnVoid),
    ]);
    local_method(
        "shirazCaptureCertificate",
        "(Ljava/net/HttpURLConnection;)V",
        2,
        ops,
    )
}

pub(super) fn extend(class: &mut SmaliClass) {
    class.fields.push(field(NAME, CERT, Modifier::Private));
    class.fields.push(field(PENDING, CERT, Modifier::Private));
    class.methods.push(implementation(
        "getCertificate",
        "()Landroid/net/http/SslCertificate;",
        1,
        vec![
            Op(IGetObject {
                dest: v(0),
                object: p(0),
                field: member(VIEW, NAME, CERT),
            }),
            Op(ReturnObject { src: v(0) }),
        ],
    ));
    class.methods.push(implementation(
        "setCertificate",
        "(Landroid/net/http/SslCertificate;)V",
        0,
        vec![
            Op(IPutObject {
                src: p(1),
                object: p(0),
                field: member(VIEW, NAME, CERT),
            }),
            Op(ReturnVoid),
        ],
    ));
    // No remembered exception decisions: a failed handshake is always fatal.
    class.methods.push(implementation(
        "clearSslPreferences",
        "()V",
        0,
        vec![Op(ReturnVoid)],
    ));
}
