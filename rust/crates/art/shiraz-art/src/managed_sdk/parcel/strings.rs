// SPDX-License-Identifier: GPL-3.0-only
//! Parcel.STRING_CREATOR reads a String without a Parcelable presence marker.
use super::super::dex::virtual_call;
use super::{PARCEL, creator};
use crate::Result;
use smali::smali_ops::p;
use smali::types::SmaliClass;

const OWNER: &str = "Landroid/os/ShirazStringCreator;";

pub(super) fn extend(class: &mut SmaliClass) -> Result<()> {
    creator::install(class, "STRING_CREATOR", OWNER)
}

pub(in super::super) fn creator() -> SmaliClass {
    creator::implementation_for(
        OWNER,
        "Ljava/lang/String;",
        virtual_call(PARCEL, "readString", "()Ljava/lang/String;", &[p(1)]),
    )
}
