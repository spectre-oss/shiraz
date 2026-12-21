// SPDX-License-Identifier: GPL-3.0-only
use super::{Compiled, Diagnostic, Expr, Op, Role, SLOTS, Shader, Stage, Type, Variable, invalid};

fn lex(source: &str) -> Compiled<Vec<&str>> {
    if source.len() > 65536 || !source.is_ascii() {
        return Err(invalid("shader source too large or non-ASCII"));
    }
    let mut tokens = Vec::new();
    let mut rest = source;
    while !rest.is_empty() {
        if tokens.len() >= 4096 {
            return Err(invalid("too many tokens"));
        }
        if rest.starts_with("//") {
            rest = rest.split_once('\n').map_or("", |(_, tail)| tail);
            continue;
        }
        if let Some(after) = rest.strip_prefix("/*") {
            rest = after
                .split_once("*/")
                .ok_or_else(|| invalid("unterminated comment"))?
                .1;
            continue;
        }
        if rest.starts_with('#') {
            let (line, tail) = rest.split_once('\n').unwrap_or((rest, ""));
            if !tokens.is_empty() || !matches!(line.trim(), "#version 100" | "#version 300 es") {
                return Err(invalid("unsupported preprocessor directive"));
            }
            rest = tail;
            continue;
        }
        let bytes = rest.as_bytes();
        let first = bytes[0];
        if first.is_ascii_whitespace() {
            rest = rest.trim_start();
            continue;
        }
        let mut len = 1;
        if first.is_ascii_alphabetic() || first == b'_' {
            while bytes
                .get(len)
                .is_some_and(|c| c.is_ascii_alphanumeric() || *c == b'_')
            {
                len += 1;
            }
        } else if first.is_ascii_digit()
            || (first == b'.' && bytes.get(1).is_some_and(u8::is_ascii_digit))
        {
            while bytes
                .get(len)
                .is_some_and(|c| c.is_ascii_digit() || *c == b'.')
            {
                len += 1;
            }
            if matches!(bytes.get(len), Some(b'e' | b'E')) {
                len += 1;
                if matches!(bytes.get(len), Some(b'+' | b'-')) {
                    len += 1;
                }
                while bytes.get(len).is_some_and(u8::is_ascii_digit) {
                    len += 1;
                }
            }
        }
        tokens.push(&rest[..len]);
        rest = &rest[len..];
    }
    Ok(tokens)
}

struct Parser<'s> {
    tokens: Vec<&'s str>,
    pos: usize,
    shader: Shader,
    next: usize,
}
pub(super) fn compile(stage: Stage, source: &str) -> Compiled<Shader> {
    let mut p = Parser {
        tokens: lex(source)?,
        pos: 0,
        shader: Shader {
            stage,
            vars: Vec::new(),
            code: Vec::new(),
            result: usize::MAX,
        },
        next: 0,
    };
    if stage == Stage::Fragment {
        p.declare("gl_FragCoord", Role::Coord, Type::Vec4, 1, None)?;
    } else {
        p.declare("gl_Position", Role::Result, Type::Vec4, 1, None)?;
    }
    while !p.accept("void") {
        if p.accept("precision") {
            p.precision();
            if !matches!(p.take()?, "float" | "int" | "sampler2D") {
                return Err(p.error("invalid precision"));
            }
            p.require(";")?;
        } else {
            p.declaration()?;
        }
    }
    if stage == Stage::Fragment && p.shader.result == usize::MAX {
        p.declare("gl_FragColor", Role::Result, Type::Vec4, 1, None)?;
    }
    p.require("main")?;
    p.require("(")?;
    p.accept("void");
    p.require(")")?;
    p.require("{")?;
    while !p.accept("}") {
        p.assignment()?;
    }
    if p.pos != p.tokens.len() {
        return Err(p.error("unexpected code after main"));
    }
    if !p.shader.vars(Role::Result).any(|v| v.initialized) {
        return Err(p.error("missing shader output"));
    }
    Ok(p.shader)
}
impl<'s> Parser<'s> {
    fn error(&self, message: &'static str) -> Diagnostic {
        Diagnostic {
            token: self.pos,
            message,
        }
    }
    fn peek(&self) -> Option<&'s str> {
        self.tokens.get(self.pos).copied()
    }
    fn take(&mut self) -> Compiled<&'s str> {
        let token = self
            .peek()
            .ok_or_else(|| self.error("unexpected end of source"))?;
        self.pos += 1;
        Ok(token)
    }
    fn accept(&mut self, want: &str) -> bool {
        if self.peek() == Some(want) {
            self.pos += 1;
            true
        } else {
            false
        }
    }
    fn require(&mut self, want: &str) -> Compiled<()> {
        if self.accept(want) {
            Ok(())
        } else {
            Err(self.error("unexpected token"))
        }
    }
    fn number(&mut self) -> Compiled<usize> {
        self.take()?
            .parse()
            .map_err(|_| self.error("expected a nonnegative integer"))
    }
    fn precision(&mut self) {
        if matches!(self.peek(), Some("lowp" | "mediump" | "highp")) {
            self.pos += 1;
        }
    }
    fn allocate(&mut self, n: usize, kind: Type) -> Compiled<Expr> {
        let index = self.next;
        self.next = n
            .checked_mul(kind.columns())
            .and_then(|n| n.checked_add(index))
            .filter(|&end| end <= SLOTS && end > index)
            .ok_or_else(|| self.error("register capacity exceeded"))?;
        Ok(Expr { index, kind })
    }
    fn emit(&mut self, kind: Type, op: Op) -> Compiled<Expr> {
        let expr = self.allocate(1, kind)?;
        self.shader.code.push((expr.index, op));
        Ok(expr)
    }
    fn declare(
        &mut self,
        name: &str,
        role: Role,
        kind: Type,
        count: usize,
        location: Option<usize>,
    ) -> Compiled<usize> {
        if self.shader.vars.iter().any(|v| v.name == name) {
            return Err(self.error("duplicate name"));
        }
        if role != Role::Uniform && (kind.columns() > 1 || count != 1 || kind == Type::Sampler2D) {
            return Err(self.error("only uniforms may be matrices, arrays or samplers"));
        }
        if matches!(role, Role::Input | Role::Output | Role::Attribute) && kind.integer() {
            return Err(self.error("only floating-point attributes and varyings are supported"));
        }
        let expr = self.allocate(count, kind)?;
        if role == Role::Result {
            if self.shader.result != usize::MAX || kind != Type::Vec4 {
                return Err(self.error("expected one vec4 output"));
            }
            self.shader.result = expr.index;
        }
        let initialized = matches!(
            role,
            Role::Coord | Role::Attribute | Role::Input | Role::Uniform
        );
        let id = self.shader.vars.len();
        self.shader.vars.push(Variable {
            name: name.into(),
            role,
            expr,
            count,
            location,
            initialized,
        });
        Ok(id)
    }
    fn name(&mut self) -> Compiled<&'s str> {
        let name = self.take()?;
        if name.starts_with("gl_")
            || name.len() > 128
            || Type::parse(name).is_some()
            || !name.as_bytes()[0].is_ascii_alphabetic() && !name.starts_with('_')
        {
            return Err(self.error("invalid identifier"));
        }
        Ok(name)
    }
    fn declaration(&mut self) -> Compiled<()> {
        let location = if self.accept("layout") {
            self.require("(")?;
            self.require("location")?;
            self.require("=")?;
            let n = self.number()?;
            self.require(")")?;
            Some(n)
        } else {
            None
        };
        let role = match (self.shader.stage, self.take()?) {
            (_, "uniform") => Role::Uniform,
            (Stage::Vertex, "attribute" | "in") => Role::Attribute,
            (Stage::Vertex, "varying" | "out") => Role::Output,
            (Stage::Fragment, "varying" | "in") => Role::Input,
            (Stage::Fragment, "out") => Role::Result,
            _ => return Err(self.error("unsupported declaration")),
        };
        if location.is_some()
            && role != Role::Attribute
            && !(role == Role::Result && location == Some(0))
        {
            return Err(self.error("unsupported explicit location"));
        }
        self.precision();
        let kind = Type::parse(self.take()?).ok_or_else(|| self.error("unknown type"))?;
        let name = self.name()?;
        let count = if self.accept("[") {
            let n = self.number()?;
            self.require("]")?;
            n
        } else {
            1
        };
        self.require(";")?;
        self.declare(name, role, kind, count, location)?;
        Ok(())
    }
    fn variable(&self, name: &str) -> Compiled<usize> {
        self.shader
            .vars
            .iter()
            .position(|v| v.name == name)
            .ok_or_else(|| self.error("unknown variable"))
    }
    fn assignment(&mut self) -> Compiled<()> {
        self.precision();
        let first = self.take()?;
        let id = if let Some(kind) = Type::parse(first) {
            let name = self.name()?;
            self.declare(name, Role::Local, kind, 1, None)?
        } else {
            self.variable(first)?
        };
        if !matches!(
            self.shader.vars[id].role,
            Role::Result | Role::Output | Role::Local
        ) {
            return Err(self.error("assignment to read-only variable"));
        }
        self.require("=")?;
        let value = self.expression(0, 0)?;
        self.require(";")?;
        let target = &mut self.shader.vars[id];
        if value.kind != target.expr.kind {
            return Err(self.error("incompatible assignment"));
        }
        target.initialized = true;
        self.shader
            .code
            .push((target.expr.index, Op::Copy(value.index)));
        Ok(())
    }

    fn expression(&mut self, precedence: u8, depth: usize) -> Compiled<Expr> {
        if depth > 32 {
            return Err(self.error("expression is too deeply nested"));
        }
        let first = self.take()?;
        let mut left = match first {
            "(" => {
                let v = self.expression(0, depth + 1)?;
                self.require(")")?;
                v
            }
            "-" => {
                let v = self.expression(3, depth + 1)?;
                self.plain(v)?;
                self.emit(v.kind, Op::Neg(v.index))?
            }
            _ if first.as_bytes()[0].is_ascii_digit() || first.starts_with('.') => {
                let value = first
                    .parse::<f32>()
                    .ok()
                    .filter(|v| v.is_finite())
                    .ok_or_else(|| self.error("invalid number"))?;
                let kind = if first.contains(['.', 'e', 'E']) {
                    Type::Float
                } else {
                    Type::Int
                };
                self.emit(kind, Op::Constant([value; 4]))?
            }
            _ if self.accept("(") => {
                let mut args = Vec::new();
                loop {
                    if args.len() == 4 {
                        return Err(self.error("too many arguments"));
                    }
                    args.push(self.expression(0, depth + 1)?);
                    if !self.accept(",") {
                        break;
                    }
                }
                self.require(")")?;
                self.call(first, &args)?
            }
            _ => {
                let id = self.variable(first)?;
                if !self.shader.vars[id].initialized {
                    return Err(self.error("uninitialized variable"));
                }
                let mut v = self.shader.vars[id].expr;
                let count = self.shader.vars[id].count;
                if self.accept("[") {
                    let i = self.number()?;
                    if i >= count {
                        return Err(self.error("index out of range"));
                    }
                    self.require("]")?;
                    v.index += i * v.kind.columns();
                } else if count != 1 {
                    return Err(self.error("array index required"));
                }
                v
            }
        };
        while self.accept(".") {
            self.plain(left)?;
            let channels = self.take()?;
            if channels.len() > 4 {
                return Err(self.error("invalid swizzle"));
            }
            let space = ["xyzw", "rgba", "stpq"]
                .iter()
                .copied()
                .find(|set| channels.chars().all(|c| set.contains(c)))
                .ok_or_else(|| self.error("invalid swizzle"))?;
            let mut lanes = [(left.index, 0); 4];
            for (i, c) in channels.chars().enumerate() {
                let j = space.find(c).unwrap();
                if j >= left.kind.width() {
                    return Err(self.error("swizzle out of range"));
                }
                lanes[i].1 = j;
            }
            let kind = Type::vector(channels.len(), left.kind.integer());
            left = self.emit(kind, Op::Construct(lanes, kind.integer()))?;
        }
        loop {
            let rank = match self.peek() {
                Some("+" | "-") => 1,
                Some("*" | "/") => 2,
                _ => break,
            };
            if rank <= precedence {
                break;
            }
            let op = self.take()?.as_bytes()[0] as char;
            let right = self.expression(rank, depth + 1)?;
            left = self.binary(op, left, right)?;
        }
        Ok(left)
    }
    fn plain(&self, v: Expr) -> Compiled<()> {
        if v.kind == Type::Sampler2D || v.kind.columns() != 1 {
            return Err(self.error("expected a scalar or vector"));
        }
        Ok(())
    }
    fn expand(&mut self, v: Expr, n: usize) -> Compiled<usize> {
        self.plain(v)?;
        if v.kind.width() == n {
            Ok(v.index)
        } else if v.kind.width() == 1 {
            Ok(self
                .emit(
                    Type::vector(n, v.kind.integer()),
                    Op::Construct([(v.index, 0); 4], false),
                )?
                .index)
        } else {
            Err(self.error("vector widths do not match"))
        }
    }
    fn binary(&mut self, op: char, a: Expr, b: Expr) -> Compiled<Expr> {
        if a.kind.columns() > 1 && op == '*' && b.kind == Type::vector(a.kind.columns(), false) {
            return self.emit(b.kind, Op::Multiply(a.index, b.index, a.kind.columns()));
        }
        if a.kind.integer() || b.kind.integer() {
            return Err(self.error("use explicit floating-point operands"));
        }
        let n = a.kind.width().max(b.kind.width());
        let left = self.expand(a, n)?;
        let right = self.expand(b, n)?;
        self.emit(Type::vector(n, false), Op::Binary(op, left, right))
    }
    fn call(&mut self, name: &str, args: &[Expr]) -> Compiled<Expr> {
        if let Some(kind) = Type::parse(name) {
            if kind.columns() > 1 || kind == Type::Sampler2D {
                return Err(self.error("unsupported constructor"));
            }
            let mut lanes = [(args[0].index, 0); 4];
            let mut n = 0;
            for &arg in args {
                self.plain(arg)?;
                for i in 0..arg.kind.width() {
                    if n >= kind.width() {
                        return Err(self.error("too many constructor components"));
                    }
                    lanes[n] = (arg.index, i);
                    n += 1;
                }
            }
            if n != 1 && n != kind.width() {
                return Err(self.error("too few constructor components"));
            }
            return self.emit(kind, Op::Construct(lanes, kind.integer()));
        }
        if let ("texture" | "texture2D", [unit, uv]) = (name, args)
            && self.shader.stage == Stage::Fragment
            && unit.kind == Type::Sampler2D
            && uv.kind == Type::Vec2
        {
            return self.emit(Type::Vec4, Op::Sample(unit.index, uv.index));
        }
        for &arg in args {
            self.plain(arg)?;
            if arg.kind.integer() {
                return Err(self.error("expected a floating-point argument"));
            }
        }
        match (name, args) {
            ("min", [a, b]) => self.binary('<', *a, *b),
            ("max", [a, b]) => self.binary('>', *a, *b),
            ("dot", [a, b]) if a.kind == b.kind => {
                self.emit(Type::Float, Op::Dot(a.index, b.index, a.kind.width()))
            }
            ("abs", [a]) => self.emit(a.kind, Op::Abs(a.index)),
            ("normalize", [a]) => self.emit(a.kind, Op::Normalize(a.index, a.kind.width())),
            ("mix", [a, b, t]) if a.kind == b.kind => {
                let f = self.expand(*t, a.kind.width())?;
                self.emit(a.kind, Op::Mix(a.index, b.index, f))
            }
            ("clamp", [a, b, c]) => {
                let low = self.expand(*b, a.kind.width())?;
                let high = self.expand(*c, a.kind.width())?;
                self.emit(a.kind, Op::Clamp(a.index, low, high))
            }
            _ => Err(self.error("unsupported function or arguments")),
        }
    }
}
