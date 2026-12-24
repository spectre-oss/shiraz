// SPDX-License-Identifier: GPL-3.0-only
//! Extend the software graphics backend with Android's higher-level overloads.
//! Keep allocation limits, mutability, pixel conversions and liveness checks
//! in the original Bitmap, Canvas and BitmapFactory implementation.
mod bitmap;
mod color;
mod factory;
mod picture;

use super::dex::*;
use shiraz_types::android::SdkLevel;
use smali::smali_ops::{DexOp::*, p, v};
use smali::types::{
    Modifier, SmaliClass,
    SmaliOp::{self, Label, Op},
};

pub(super) const BITMAP: &str = "Landroid/graphics/Bitmap;";
const CONFIG: &str = "Landroid/graphics/Bitmap$Config;";
const FACTORY: &str = "Landroid/graphics/BitmapFactory;";
const OPTIONS: &str = "Landroid/graphics/BitmapFactory$Options;";
const COLOR: &str = "Landroid/graphics/Color;";
const SPACE: &str = "Landroid/graphics/ColorSpace;";
const METRICS: &str = "Landroid/util/DisplayMetrics;";
pub(super) const CLASSES: [&str; 4] = [BITMAP, FACTORY, OPTIONS, COLOR];

pub(super) fn extend(class: &mut SmaliClass, owner: &str, sdk: SdkLevel) {
    match owner {
        BITMAP => {
            bitmap::extend(class, sdk);
            if sdk.level() >= 28 {
                picture::extend(class);
            }
        }
        COLOR => color::extend(class),
        FACTORY => factory::extend(class),
        OPTIONS => factory::options(class),
        _ => unreachable!(),
    }
}
