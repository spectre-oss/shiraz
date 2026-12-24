// SPDX-License-Identifier: GPL-3.0-only
//! The Linux ART runtime supplies ICU on the boot class path. Changing an
//! application class path cannot extend that copy. Reuse its exact class,
//! constants and serialization code, with an earlier boot entry only on 33.
use super::{dex::*, *};
use smali::smali_ops::p;

const UNIT: &str = "Landroid/icu/util/MeasureUnit;";
const STRING: &str = "()Ljava/lang/String;";

pub(crate) fn stage_boot(
    work: &Path,
    sdk: SdkLevel,
    host: &Path,
    system: shiraz_types::HostOs,
) -> Result<Option<PathBuf>> {
    if sdk.level() < 33 || system != shiraz_types::HostOs::Linux {
        return Ok(None);
    }
    let bytes = read_jar(&host.join("framework/core-libart-hostdex.jar"))?;
    let Some(mut class) = select_classes(&bytes, &[UNIT])?.pop() else {
        return Ok(None);
    };
    if class
        .methods
        .iter()
        .any(|m| m.name == "getIdentifier" && m.signature.to_jni() == STRING)
    {
        return Ok(None);
    }
    // This ICU version represents its predefined CLDR units by type and
    // canonical subtype. getIdentifier omits the category ("length", etc).
    method(&mut class, "getSubtype", STRING)?;
    class.methods.push(implementation(
        "getIdentifier",
        STRING,
        1,
        vec![
            virtual_call(UNIT, "getSubtype", STRING, &[p(0)]),
            Op(DexOp::MoveResultObject { dest: v(0) }),
            Op(DexOp::ReturnObject { src: v(0) }),
        ],
    ));
    let bytes = build_dex_file_bytes(&[class]).map_err(dex_error)?;
    let path = work.join(format!("sdk-{sdk}-icu.dex"));
    atomic_write_file(&path, &bytes, 0o400, false)?;
    Ok(Some(path))
}
