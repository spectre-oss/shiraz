// SPDX-License-Identifier: GPL-3.0-only
//! Subsample descriptions are metadata. Shiraz has no built-in DRM provider.
//! The default service must never invent sessions, key material or licenses.
use crate::{Error, Result};
use zeroize::Zeroizing;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Clear = 0,
    AesCtr = 1,
    AesCbc = 2,
    AesCbcCts = 3,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Pattern {
    pub encrypt_blocks: u32,
    pub skip_blocks: u32,
}

pub struct CryptoInfo {
    key: Zeroizing<[u8; 16]>,
    iv: Zeroizing<[u8; 16]>,
    mode: Mode,
    clear: Vec<usize>,
    encrypted: Vec<usize>,
    pub pattern: Pattern,
}
impl CryptoInfo {
    pub fn new(
        key: [u8; 16],
        iv: [u8; 16],
        mode: Mode,
        clear: Option<&[usize]>,
        encrypted: &[usize],
    ) -> Result<Self> {
        if !(1..=65536).contains(&encrypted.len())
            || clear.is_some_and(|c| c.len() != encrypted.len())
        {
            return Err(Error::Invalid);
        }
        let clear = clear.map_or_else(|| vec![0; encrypted.len()], |c| c.to_vec());
        clear
            .iter()
            .chain(encrypted)
            .try_fold(0usize, |sum, n| sum.checked_add(*n).ok_or(Error::TooLarge))?;
        Ok(Self {
            key: Zeroizing::new(key),
            iv: Zeroizing::new(iv),
            mode,
            clear,
            encrypted: encrypted.to_vec(),
            pattern: Pattern::default(),
        })
    }
    pub fn subsamples(&self) -> usize {
        self.encrypted.len()
    }
    pub fn clear_bytes(&self) -> &[usize] {
        &self.clear
    }
    pub fn encrypted_bytes(&self) -> &[usize] {
        &self.encrypted
    }
    pub fn key(&self) -> &[u8; 16] {
        &self.key
    }
    pub fn iv(&self) -> &[u8; 16] {
        &self.iv
    }
    pub fn mode(&self) -> Mode {
        self.mode
    }
}

pub type Uuid = [u8; 16];

/// Rust callers may supply a provider. The default capability query reports
/// unavailable, matching the C++ runtime when no Android provider is installed.
pub trait Provider {
    fn supports(&self, scheme: &Uuid, mime: Option<&str>) -> bool;
    fn requires_secure_decoder(&self, mime: &str) -> bool;
    fn create_drm(&self, scheme: &Uuid) -> Result<Box<dyn Drm>>;
    fn create_crypto(&self, scheme: &Uuid, init: &[u8]) -> Result<Box<dyn MediaCrypto>>;
}
pub trait MediaCrypto: Send {
    fn requires_secure_decoder(&self, mime: &str) -> bool;
}
pub type EventListener = Box<dyn Fn(&[u8], i32, i32, &[u8]) + Send + Sync>;
pub struct Request {
    pub data: Vec<u8>,
    pub url: String,
}
pub trait Drm: Send {
    fn set_listener(&mut self, listener: Option<EventListener>) -> Result<()>;
    fn open_session(&mut self) -> Result<Vec<u8>>;
    fn close_session(&mut self, id: &[u8]) -> Result<()>;
    fn key_request(
        &mut self,
        scope: &[u8],
        data: &[u8],
        mime: &str,
        kind: i32,
        params: &[(&str, &str)],
    ) -> Result<Request>;
    fn provide_key_response(&mut self, scope: &[u8], response: &[u8]) -> Result<Vec<u8>>;
    fn provision_request(&mut self) -> Result<Request>;
    fn provide_provision_response(&mut self, response: &[u8]) -> Result<()>;
    fn set_property_string(&mut self, name: &str, value: &str) -> Result<()>;
    fn set_property_bytes(&mut self, name: &str, value: &[u8]) -> Result<()>;
}
pub struct NoProvider;
impl Provider for NoProvider {
    fn supports(&self, _: &Uuid, _: Option<&str>) -> bool {
        false
    }
    fn requires_secure_decoder(&self, _: &str) -> bool {
        false
    }
    fn create_drm(&self, _: &Uuid) -> Result<Box<dyn Drm>> {
        Err(Error::Unsupported)
    }
    fn create_crypto(&self, _: &Uuid, _: &[u8]) -> Result<Box<dyn MediaCrypto>> {
        Err(Error::Unsupported)
    }
}
