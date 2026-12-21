// SPDX-License-Identifier: GPL-3.0-only
//! Typed, owned equivalents of AMediaFormat values and buffer metadata.
use crate::{Error, Result};
pub use shiraz_window::Rect;
use std::{collections::BTreeMap, fmt};

/// One MP4 edit, expressed on the movie timeline in microseconds. An
/// empty segment inserts a gap. The playback rate uses signed 16.16 format.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Edit {
    pub duration_us: u64,
    pub media_start_us: Option<u64>,
    pub rate: i32,
}

#[derive(Clone, Debug, PartialEq)]
enum Value {
    I32(i32),
    I64(i64),
    Float(f32),
    Double(f64),
    Size(usize),
    Rect(Rect),
    String(String),
    Buffer(Vec<u8>),
    Edits(Vec<Edit>),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct MediaFormat(BTreeMap<String, Value>);

macro_rules! properties {
    ($($get:ident, $set:ident, $ty:ty, $variant:ident);+ $(;)?)=>{
        $(
        pub fn $get(&self,key:&str)->Option<$ty>{
            match self.0.get(key)? { Value::$variant(v)=>Some(*v), _=>None }
        }
        pub fn $set(&mut self,key:impl Into<String>,value:$ty){
            self.0.insert(key.into(),Value::$variant(value));
        }
        )+
    }
}
impl MediaFormat {
    pub fn new(mime: impl Into<String>) -> Self {
        let mut f = Self::default();
        f.set_string("mime", mime);
        f
    }
    pub fn clear(&mut self) {
        self.0.clear();
    }
    pub fn mime(&self) -> Option<&str> {
        self.string("mime")
    }
    pub fn edits(&self) -> &[Edit] {
        match self.0.get("edit-list") {
            Some(Value::Edits(v)) => v,
            _ => &[],
        }
    }
    pub fn set_edits(&mut self, edits: Vec<Edit>) -> Result<()> {
        if edits.len() > 65536 {
            return Err(Error::TooLarge);
        }
        let mut total = 0u64;
        for edit in &edits {
            total = total
                .checked_add(edit.duration_us)
                .ok_or(Error::OutOfRange)?;
            if edit.media_start_us.is_some_and(|x| x > i64::MAX as u64) {
                return Err(Error::OutOfRange);
            }
        }
        self.0.insert("edit-list".into(), Value::Edits(edits));
        Ok(())
    }
    properties! {
        i32,set_i32,i32,I32;
        i64,set_i64,i64,I64;
        float,set_float,f32,Float;
        double,set_double,f64,Double;
        size,set_size,usize,Size;
        rect,set_rect,Rect,Rect;
    }
    pub fn set_string(&mut self, key: impl Into<String>, value: impl Into<String>) {
        self.0.insert(key.into(), Value::String(value.into()));
    }
    pub fn string(&self, key: &str) -> Option<&str> {
        match self.0.get(key)? {
            Value::String(v) => Some(v),
            _ => None,
        }
    }
    pub fn set_buffer(&mut self, key: impl Into<String>, bytes: &[u8]) -> Result<()> {
        if bytes.len() > 16 * 1024 * 1024 {
            return Err(Error::TooLarge);
        }
        self.0.insert(key.into(), Value::Buffer(bytes.into()));
        Ok(())
    }
    pub fn buffer(&self, key: &str) -> Option<&[u8]> {
        match self.0.get(key)? {
            Value::Buffer(v) => Some(v),
            _ => None,
        }
    }
}
impl fmt::Display for MediaFormat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("{")?;
        for (i, (key, val)) in self.0.iter().enumerate() {
            if i > 0 {
                f.write_str(", ")?;
            }
            write!(f, "{key}:")?;
            match val {
                Value::I32(v) => write!(f, "{v}"),
                Value::I64(v) => write!(f, "{v}"),
                Value::Float(v) => write!(f, "{v:.6}"),
                Value::Double(v) => write!(f, "{v:.6}"),
                Value::Size(v) => write!(f, "{v}"),
                Value::String(v) => f.write_str(v),
                Value::Rect(r) => write!(f, "rect({},{},{},{})", r.left, r.top, r.right, r.bottom),
                Value::Buffer(v) => write!(f, "buffer({})", v.len()),
                Value::Edits(v) => write!(f, "edits({})", v.len()),
            }?;
        }
        f.write_str("}")
    }
}

pub const SYNC: u32 = 1;
pub const CODEC_CONFIG: u32 = 2;
pub const END_OF_STREAM: u32 = 4;
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BufferInfo {
    pub offset: usize,
    pub size: usize,
    pub time_us: i64,
    pub flags: u32,
}
impl BufferInfo {
    pub fn slice(self, data: &[u8]) -> Result<&[u8]> {
        let end = self
            .offset
            .checked_add(self.size)
            .ok_or(Error::OutOfRange)?;
        data.get(self.offset..end).ok_or(Error::OutOfRange)
    }
}
