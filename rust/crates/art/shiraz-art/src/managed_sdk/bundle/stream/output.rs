// SPDX-License-Identifier: GPL-3.0-only
//! Enforce the size limit on actual encoded bytes, including XML escapes.
use super::*;

const FILTER: &str = "Ljava/io/FilterOutputStream;";
const OUTPUT: &str = "Ljava/io/OutputStream;";
pub(super) const INIT: &str = "(Ljava/io/OutputStream;)V";

pub(in super::super::super) fn output() -> SmaliClass {
    let mut init = implementation(
        "<init>",
        INIT,
        1,
        vec![
            Op(InvokeDirect {
                registers: vec![p(0), p(1)],
                method: call(FILTER, "<init>", INIT),
            }),
            Op(Const {
                dest: v(0),
                value: MAX_BYTES,
            }),
            Op(IPut {
                src: v(0),
                object: p(0),
                field: member(STREAM, "remaining", "I"),
            }),
            Op(ReturnVoid),
        ],
    );
    init.modifiers.push(Modifier::Constructor);
    SmaliClass {
        name: ObjectIdentifier::from_jni_type(STREAM),
        modifiers: vec![Modifier::Final],
        super_class: ObjectIdentifier::from_jni_type(FILTER),
        implements: vec![],
        source: None,
        file_path: None,
        annotations: Vec::new(),
        fields: vec![field("remaining", "I", Modifier::Private)],
        methods: vec![init, write(true), write(false)],
    }
}

fn write(single: bool) -> SmaliMethod {
    let mut ops = Vec::new();
    let (sig, args, size) = if single {
        ops.push(Op(Const4 {
            dest: v(1),
            value: 1,
        }));
        ("(I)V", vec![v(0), p(1)], v(1))
    } else {
        ops.push(Op(IfLtz {
            reg: p(3),
            offset: label("invalid"),
        }));
        ("([BII)V", vec![v(0), p(1), p(2), p(3)], p(3))
    };
    let remaining = member(STREAM, "remaining", "I");
    ops.extend([
        Op(IGet {
            dest: v(0),
            object: p(0),
            field: remaining.clone(),
        }),
        Op(IfGt {
            reg1: size.clone(),
            reg2: v(0),
            offset: label("invalid"),
        }),
        Op(SubInt {
            dest: v(0),
            src1: v(0),
            src2: size,
        }),
        Op(IPut {
            src: v(0),
            object: p(0),
            field: remaining,
        }),
        Op(IGetObject {
            dest: v(0),
            object: p(0),
            field: member(FILTER, "out", OUTPUT),
        }),
        virtual_call(OUTPUT, "write", sig, &args),
        Op(ReturnVoid),
        Label(label("invalid")),
    ]);
    ops.extend(exception(IO, "Persistable XML exceeds byte limit"));
    implementation("write", sig, 2, ops)
}
