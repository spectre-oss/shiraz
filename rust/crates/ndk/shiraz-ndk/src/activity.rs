// SPDX-License-Identifier: GPL-3.0-only
use crate::assets::AssetManager;
use std::path::PathBuf;

/// The activity owns its state. Shared callers may use a Mutex rather than a
/// process-wide map keyed by native addresses.
#[derive(Debug)]
pub struct NativeActivity {
    pub internal_path: PathBuf,
    pub external_path: PathBuf,
    pub obb_path: PathBuf,
    pub assets: AssetManager,
    pub sdk_version: i32,
    pub window_format: i32,
    pub window_flags: u32,
    pub soft_input_visible: bool,
    pub soft_input_flags: u32,
    finished: bool,
}
impl NativeActivity {
    pub fn new(
        internal_path: PathBuf,
        external_path: PathBuf,
        obb_path: PathBuf,
        assets: AssetManager,
    ) -> Self {
        Self {
            internal_path,
            external_path,
            obb_path,
            assets,
            sdk_version: i32::from(shiraz_types::android::SdkLevel::from_environment().level()),
            window_format: 1,
            window_flags: 0,
            soft_input_visible: false,
            soft_input_flags: 0,
            finished: false,
        }
    }
    pub fn set_window_flags(&mut self, add: u32, remove: u32) {
        self.window_flags = (self.window_flags | add) & !remove;
    }
    pub fn show_soft_input(&mut self, flags: u32) {
        self.soft_input_flags = flags;
        self.soft_input_visible = true;
    }
    pub fn hide_soft_input(&mut self, flags: u32) {
        self.soft_input_flags = flags;
        self.soft_input_visible = false;
    }
    pub fn finish(&mut self) {
        self.finished = true;
    }
    pub fn is_finished(&self) -> bool {
        self.finished
    }
}
