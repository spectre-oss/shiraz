// SPDX-License-Identifier: GPL-3.0-only
//! Read-only AndroidCAStore for clients that enumerate system roots.
//!
//! Register only when the existing host trust provider is available. Load a
//! separate certificate-only BKS snapshot from its public anchor source. Do
//! not expose the validation cache, import private keys, or change any TLS,
//! application network security config, or trust manager settings.
use super::{dex::*, dex_error};
use crate::Result;
use smali::smali_ops::{DexOp::*, p, v};
use smali::types::{
    Modifier, ObjectIdentifier, SmaliClass, SmaliMethod,
    SmaliOp::{self, Op},
};

pub(super) const PROVIDER: &str = "Lshiraz/runtime/HostTrustProvider;";
const STORE: &str = "Lshiraz/runtime/AndroidCAStore;";
const SPI: &str = "Ljava/security/KeyStoreSpi;";
const KEYS: &str = "Ljava/security/KeyStore;";
const FACTORY: &str = "Ljava/security/cert/CertificateFactory;";
const STREAM: &str = "Ljava/io/ByteArrayInputStream;";

pub(super) fn provider(class: &mut SmaliClass) -> Result<()> {
    let init = method(class, "<init>", "()V")?;
    let i = init
        .ops
        .iter()
        .position(|op| {
            matches!(
                op, Op(InvokeDirect { method, .. })
                    if method.class == "Ljava/security/Provider;" && method.name == "<init>"
            )
        })
        .ok_or_else(|| dex_error("missing host trust provider constructor"))?;
    init.locals = init.locals.max(2);
    init.ops.splice(
        i + 1..i + 1,
        [
            Op(ConstString {
                dest: v(0),
                value: "KeyStore.AndroidCAStore".into(),
            }),
            Op(ConstString {
                dest: v(1),
                value: "shiraz.runtime.AndroidCAStore".into(),
            }),
            virtual_call(
                PROVIDER,
                "put",
                "(Ljava/lang/Object;Ljava/lang/Object;)Ljava/lang/Object;",
                &[p(0), v(0), v(1)],
            ),
        ],
    );
    // Keep the JNI entry private and provide package access only to the
    // same public certificate bytes it already makes available for PKIX.
    let mut anchors = implementation(
        "shirazSystemAnchors",
        "()[[B",
        1,
        vec![
            Op(InvokeStatic {
                registers: vec![],
                method: call(PROVIDER, "anchors", "()[[B"),
            }),
            Op(MoveResultObject { dest: v(0) }),
            Op(ReturnObject { src: v(0) }),
        ],
    );
    anchors.modifiers = vec![Modifier::Static];
    class.methods.push(anchors);
    Ok(())
}

fn load() -> SmaliMethod {
    let mut ops = vec![
        Op(IfNez {
            reg: p(1),
            offset: label("invalid"),
        }),
        Op(IfNez {
            reg: p(2),
            offset: label("invalid"),
        }),
        Op(InvokeStatic {
            registers: vec![],
            method: call(PROVIDER, "shirazSystemAnchors", "()[[B"),
        }),
        Op(MoveResultObject { dest: v(0) }),
        Op(IfEqz {
            reg: v(0),
            offset: label("invalid"),
        }),
        Op(ArrayLength {
            dest: v(1),
            array: v(0),
        }),
        Op(IfEqz {
            reg: v(1),
            offset: label("invalid"),
        }),
        Op(ConstString {
            dest: v(2),
            value: "BKS".into(),
        }),
        Op(InvokeStatic {
            registers: vec![v(2)],
            method: call(
                KEYS,
                "getInstance",
                "(Ljava/lang/String;)Ljava/security/KeyStore;",
            ),
        }),
        Op(MoveResultObject { dest: v(2) }),
        virtual_call(
            KEYS,
            "load",
            "(Ljava/io/InputStream;[C)V",
            &[v(2), p(1), p(2)],
        ),
        Op(ConstString {
            dest: v(3),
            value: "X.509".into(),
        }),
        Op(InvokeStatic {
            registers: vec![v(3)],
            method: call(
                FACTORY,
                "getInstance",
                "(Ljava/lang/String;)Ljava/security/cert/CertificateFactory;",
            ),
        }),
        Op(MoveResultObject { dest: v(3) }),
        Op(Const4 {
            dest: v(4),
            value: 0,
        }),
        SmaliOp::Label(label("next")),
        Op(IfGe {
            reg1: v(4),
            reg2: v(1),
            offset: label("ready"),
        }),
        Op(AGetObject {
            dest: v(5),
            array: v(0),
            index: v(4),
        }),
        Op(NewInstance {
            dest: v(6),
            class: STREAM.into(),
        }),
        Op(InvokeDirect {
            registers: vec![v(6), v(5)],
            method: call(STREAM, "<init>", "([B)V"),
        }),
        virtual_call(
            FACTORY,
            "generateCertificate",
            "(Ljava/io/InputStream;)Ljava/security/cert/Certificate;",
            &[v(3), v(6)],
        ),
        Op(MoveResultObject { dest: v(6) }),
        Op(InvokeStatic {
            registers: vec![v(4)],
            method: call("Ljava/lang/Integer;", "toString", "(I)Ljava/lang/String;"),
        }),
        Op(MoveResultObject { dest: v(5) }),
        Op(ConstString {
            dest: v(7),
            value: "system:".into(),
        }),
        virtual_call(
            "Ljava/lang/String;",
            "concat",
            "(Ljava/lang/String;)Ljava/lang/String;",
            &[v(7), v(5)],
        ),
        Op(MoveResultObject { dest: v(5) }),
        virtual_call(
            KEYS,
            "setCertificateEntry",
            "(Ljava/lang/String;Ljava/security/cert/Certificate;)V",
            &[v(2), v(5), v(6)],
        ),
        Op(AddIntLit8 {
            dest: v(4),
            src: v(4),
            literal: 1,
        }),
        Op(Goto {
            offset: label("next"),
        }),
        SmaliOp::Label(label("ready")),
        Op(IPutObject {
            src: v(2),
            object: p(0),
            field: member(STORE, "roots", KEYS),
        }),
        Op(ReturnVoid),
        SmaliOp::Label(label("invalid")),
    ];
    ops.extend(reject("Ljava/io/IOException;"));
    implementation("engineLoad", "(Ljava/io/InputStream;[C)V", 8, ops)
}

fn reject(exception: &str) -> Vec<SmaliOp> {
    vec![
        Op(NewInstance {
            dest: v(0),
            class: exception.into(),
        }),
        Op(ConstString {
            dest: v(1),
            value: "AndroidCAStore requires the read-only system CA bundle".into(),
        }),
        Op(InvokeDirect {
            registers: vec![v(0), v(1)],
            method: call(exception, "<init>", "(Ljava/lang/String;)V"),
        }),
        Op(Throw { src: v(0) }),
    ]
}

fn reader(name: &str, descriptor: &str) -> SmaliMethod {
    let mut args = vec![v(0)];
    if !descriptor.starts_with("()") {
        args.push(p(1));
    }
    let mut ops = vec![
        Op(IGetObject {
            dest: v(0),
            object: p(0),
            field: member(STORE, "roots", KEYS),
        }),
        virtual_call(KEYS, name, descriptor, &args),
    ];
    if descriptor.ends_with(';') {
        ops.extend([
            Op(MoveResultObject { dest: v(0) }),
            Op(ReturnObject { src: v(0) }),
        ]);
    } else {
        ops.extend([Op(MoveResult { dest: v(0) }), Op(Return { src: v(0) })]);
    }
    let mut engine = format!("engine{name}");
    engine[6..7].make_ascii_uppercase();
    implementation(&engine, descriptor, 1, ops)
}

pub(super) fn store() -> SmaliClass {
    let mut init = implementation(
        "<init>",
        "()V",
        0,
        vec![
            Op(InvokeDirect {
                registers: vec![p(0)],
                method: call(SPI, "<init>", "()V"),
            }),
            Op(ReturnVoid),
        ],
    );
    init.modifiers.push(Modifier::Constructor);
    let mut methods = vec![init, load()];
    for (name, descriptor) in [
        ("aliases", "()Ljava/util/Enumeration;"),
        ("size", "()I"),
        ("containsAlias", "(Ljava/lang/String;)Z"),
        ("isCertificateEntry", "(Ljava/lang/String;)Z"),
        ("isKeyEntry", "(Ljava/lang/String;)Z"),
        (
            "getCertificate",
            "(Ljava/lang/String;)Ljava/security/cert/Certificate;",
        ),
        (
            "getCertificateAlias",
            "(Ljava/security/cert/Certificate;)Ljava/lang/String;",
        ),
        ("getCreationDate", "(Ljava/lang/String;)Ljava/util/Date;"),
        (
            "getCertificateChain",
            "(Ljava/lang/String;)[Ljava/security/cert/Certificate;",
        ),
    ] {
        methods.push(reader(name, descriptor));
    }
    // A public certificate store never returns private or secret keys.
    methods.push(implementation(
        "engineGetKey",
        "(Ljava/lang/String;[C)Ljava/security/Key;",
        1,
        vec![
            Op(Const4 {
                dest: v(0),
                value: 0,
            }),
            Op(ReturnObject { src: v(0) }),
        ],
    ));
    for (name, descriptor) in [
        (
            "engineSetKeyEntry",
            "(Ljava/lang/String;Ljava/security/Key;[C[Ljava/security/cert/Certificate;)V",
        ),
        (
            "engineSetKeyEntry",
            "(Ljava/lang/String;[B[Ljava/security/cert/Certificate;)V",
        ),
        (
            "engineSetCertificateEntry",
            "(Ljava/lang/String;Ljava/security/cert/Certificate;)V",
        ),
        ("engineDeleteEntry", "(Ljava/lang/String;)V"),
    ] {
        methods.push(implementation(
            name,
            descriptor,
            2,
            reject("Ljava/security/KeyStoreException;"),
        ));
    }
    methods.push(implementation(
        "engineStore",
        "(Ljava/io/OutputStream;[C)V",
        2,
        reject("Ljava/io/IOException;"),
    ));
    SmaliClass {
        name: ObjectIdentifier::from_jni_type(STORE),
        modifiers: vec![Modifier::Public, Modifier::Final],
        super_class: ObjectIdentifier::from_jni_type(SPI),
        implements: vec![],
        source: None,
        file_path: None,
        annotations: vec![],
        fields: vec![field("roots", KEYS, Modifier::Private)],
        methods,
    }
}
