// SPDX-License-Identifier: GPL-3.0-only
//! Shared protocol, validation, and resource bounds across Shiraz crates.

pub const BROKER_MAGIC: u32 = 0x315A_4853;
pub const MAX_FRAME: usize = 65_536;
pub const MAX_ZHS_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_BROKER_DESCRIPTORS: usize = 1;
pub const BROKER_DEADLINE_SECS: u64 = 10;

pub const MAX_WARM_POOL_PAYLOAD: usize = 256 * 1024;
pub const WARM_POOL_EXPECTED_FDS: usize = 3;
pub const ENV_CAP: usize = 256;
pub const PROP_CAP: usize = 128;
pub const ARG_CAP: usize = 64;

pub const HOST_CONTROL_PROTOCOL_VERSION: u32 = 1;
pub const MAX_HOST_CONTROL_LINE: usize = 4096;
pub const MAX_CONTROL_ERROR_LEN: usize = 512;

pub const MAX_DAEMON_REQUEST_BYTES: usize = 65_536;
pub const MAX_DAEMON_REPLY_BYTES: usize = 2 * 1024 * 1024;

pub const MAX_NAME_LEN: usize = 1024;
pub const SHA256_HEX_LEN: usize = 64;
pub const LAUNCH_ID_HEX_LEN: usize = 32;
pub const UID_MIN: u32 = 10_000;
pub const UID_MAX: u32 = 19_999;

pub const DEFAULT_LAUNCH_WIDTH: u32 = 360;
pub const DEFAULT_LAUNCH_HEIGHT: u32 = 640;
pub const MIN_LAUNCH_DIM: u32 = 1;
pub const MAX_LAUNCH_DIM: u32 = 8192;
pub const MAX_LAUNCH_PIXELS: u64 = 16 * 1024 * 1024;
pub const MAX_LAUNCH_TIMEOUT: i32 = i32::MAX;
pub const MAX_LAUNCH_FRAMES: u32 = 600;

pub const DEFAULT_SANDBOX_MEMORY_MB: u64 = 2048;
pub const DEFAULT_SANDBOX_MAX_PROCESSES: u32 = 32;

pub const MAX_PENDING_INTENT_IDENTITY_BYTES: usize = 8192;
pub const MAX_PENDING_INTENT_PAYLOAD_BYTES: usize = 32_768;
pub const MAX_PENDING_INTENT_FILL_BYTES: usize = 32_768;

pub const MAX_SYNC_DISPATCH_STRING_BYTES: usize = 32_768;
pub const MAX_SYNC_DISPATCH_EXTRAS: usize = 128;
pub const MAX_SYNC_DISPATCH_FRAME_BYTES: usize = 65_536;
pub const MAX_SYNC_REQUEST_JSON_BYTES: usize = 32_768;

pub const MAX_JOB_DEFINITION_BYTES: usize = 32_768;
pub const MAX_JOB_LAUNCH_BYTES: usize = 65_536;

pub const MAX_DARWIN_CATALOG_BYTES: usize = 8 * 1024 * 1024;
pub const MAX_DARWIN_CATALOG_ENTRIES: usize = 4096;
pub const MAX_DARWIN_CATALOG_PATH_BYTES: usize = 4096;

pub const SHZF_MAGIC: u32 = 0x465A_4853;
pub const SHZF_VERSION: u32 = 1;
pub const SHZF_HEADER_SIZE: usize = 4096;
pub const SHZF_MAX_SIDE: u32 = 8192;
pub const SHZF_MAX_PIXELS: u64 = 16 * 1024 * 1024;
pub const SHZF_CAPACITY: usize = SHZF_HEADER_SIZE + (SHZF_MAX_PIXELS as usize) * 4;
pub const SHZF_FLAG_DETACHED: u32 = 1;

pub const SPR_MAGIC: u32 = 0x5350_5231;
pub const SPR_MAX_BYTES: usize = 4 * 1024 * 1024;
pub const SPR_MAX_ITEMS: usize = 65_536;
