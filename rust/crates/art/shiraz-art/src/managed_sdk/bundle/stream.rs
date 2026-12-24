// SPDX-License-Identifier: GPL-3.0-only
//! API 30 PersistableBundle streams. The XML vocabulary is a closed set.
//! Both directions share a global entry budget, a byte limit and a nesting
//! limit. Caller-owned streams stay open and no app classes are resolved.
use super::*;
use smali::types::{ObjectIdentifier, SmaliMethod};

mod input;
mod output;
mod read;
mod values;
mod write;

pub(in super::super) use output::output;
const MAX_BYTES: i32 = 16 * 1024 * 1024;
const MAX_ENTRIES: i32 = 65_536;
const MAX_DEPTH: i16 = 64;
const STRING: &str = "Ljava/lang/String;";
const IO: &str = "Ljava/io/IOException;";
const PARSER: &str = "Lorg/kxml2/io/KXmlParser;";
const WRITER: &str = "Lorg/xmlpull/v1/XmlSerializer;";
const STREAM: &str = "Landroid/os/ShirazXmlOutput;";
const MAP: &str = "Ljava/util/Map;";
const NESTED: &str = "pbundle_as_map";
const SPEND: &str = "([II)V";

pub(in super::super) fn extend(class: &mut SmaliClass) {
    class.methods.extend([
        budget(),
        input::decode(),
        values::parse(),
        values::tag(),
        read::stream(),
        read::map(),
        read::value(),
        read::array(),
        write::stream(),
        write::map(),
        write::array(),
    ]);
}

fn helper(name: &str, descriptor: &str, locals: u32, ops: Vec<SmaliOp>) -> SmaliMethod {
    let mut m = implementation(name, descriptor, locals, ops);
    m.modifiers = vec![Modifier::Private, Modifier::Static];
    m
}

fn text(dest: SmaliRegister, value: &str) -> SmaliOp {
    Op(ConstString {
        dest,
        value: value.into(),
    })
}

fn static_call(owner: &str, name: &str, sig: &str, args: &[SmaliRegister]) -> SmaliOp {
    Op(InvokeStatic {
        registers: args.to_vec(),
        method: call(owner, name, sig),
    })
}

fn interface(owner: &str, name: &str, sig: &str, args: &[SmaliRegister]) -> SmaliOp {
    Op(InvokeInterface {
        registers: args.to_vec(),
        method: call(owner, name, sig),
    })
}

fn construct(dest: SmaliRegister, owner: &str, sig: &str, args: &[SmaliRegister]) -> [SmaliOp; 2] {
    let mut registers = vec![dest.clone()];
    registers.extend_from_slice(args);
    [
        Op(NewInstance {
            dest,
            class: owner.into(),
        }),
        Op(InvokeDirect {
            registers,
            method: call(owner, "<init>", sig),
        }),
    ]
}

// Start with a single mutable allowance in v0. Every key and array item
// draws from it, even when keys repeat or a nested bundle is empty.
fn allowance() -> [SmaliOp; 5] {
    [
        Op(Const4 {
            dest: v(0),
            value: 1,
        }),
        Op(NewArray {
            dest: v(0),
            size_reg: v(0),
            class: "[I".into(),
        }),
        Op(Const4 {
            dest: v(1),
            value: 0,
        }),
        Op(Const {
            dest: v(2),
            value: MAX_ENTRIES,
        }),
        Op(APut {
            src: v(2),
            array: v(0),
            index: v(1),
        }),
    ]
}

fn budget() -> SmaliMethod {
    let mut ops = vec![
        Op(IfLtz {
            reg: p(1),
            offset: label("invalid"),
        }),
        Op(Const4 {
            dest: v(0),
            value: 0,
        }),
        Op(AGet {
            dest: v(1),
            array: p(0),
            index: v(0),
        }),
        Op(IfGt {
            reg1: p(1),
            reg2: v(1),
            offset: label("invalid"),
        }),
        Op(SubInt {
            dest: v(1),
            src1: v(1),
            src2: p(1),
        }),
        Op(APut {
            src: v(1),
            array: p(0),
            index: v(0),
        }),
        Op(ReturnVoid),
        Label(label("invalid")),
    ];
    ops.extend(exception(IO, "Invalid persistable XML count"));
    helper("shirazXmlSpend", SPEND, 2, ops)
}
