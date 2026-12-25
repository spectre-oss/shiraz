// SPDX-License-Identifier: GPL-3.0-only
//! Persistent ART AOT cache (`boot.art`, framework/warm-pool/app `.odex`), `dex2oat` wrapper, and `MemoryWarmer`.

pub mod cache;
pub mod dex2oat;
pub mod error;
pub mod fingerprint;
pub mod memory_warmer;
pub mod readiness;
pub mod warm_files;

pub use cache::{
    AppAotResult, BootFrameworkResult, WarmPoolAotResult, acquire_aot_lock, ensure_app_aot,
    ensure_app_aot_with_runner, ensure_boot_and_framework_aot,
    ensure_boot_and_framework_aot_with_runner, ensure_warm_pool_aot,
    ensure_warm_pool_aot_with_runner,
};
pub use dex2oat::{
    Dex2OatInvocation, Dex2OatRunner, SystemDex2OatRunner, boot_locations, build_app_invocation,
    build_boot_invocation, build_framework_invocation, build_warm_pool_invocation,
    common_dex2oat_flags, dex2oat_env, physical_boot_classpath, wrap_dex2oat,
};
pub use error::{AotError, Result};
pub use fingerprint::{
    AppFingerprint, BOOT_JARS, BUNDLED_TTF_FONTS, BootFingerprint, DEFAULT_WARM_MAX_BYTES, FileSig,
    FrameworkFingerprint, WarmPoolFingerprint, aot_cache_root, art_isa, art_isa_for_machine,
    build_boot_fingerprint, build_framework_fingerprint, expected_boot_files, file_sig,
    python_json_dumps_sorted, python_json_sha256, sdk_overlay_name, sha256_file_cached, stat_sig,
    verify_elf,
};
pub use memory_warmer::MemoryWarmer;
pub use readiness::{
    app_aot_ready, app_aot_ready_for_isa, boot_image_ready, boot_image_ready_for_isa,
    framework_aot_ready, framework_aot_ready_for_isa, warm_pool_aot_ready,
    warm_pool_aot_ready_for_isa,
};
pub use warm_files::{
    WarmCollectConfig, collect_warm_files, collect_warm_files_with_config, default_warm_max_bytes,
};
