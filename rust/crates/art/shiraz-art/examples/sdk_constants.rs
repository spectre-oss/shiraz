// SPDX-License-Identifier: GPL-3.0-only
//! Regenerate the SDK field catalog. Only public primitive and String
//! constants missing from the trusted framework are emitted. Never copy
//! Android code into the overlay.
//!
//! cargo run --locked -p shiraz-art --example sdk_constants -- \
//!   ../build/shiraz-framework.jar \
//!   "$ANDROID_HOME"/platforms/android-{27..33}/android.jar > /tmp/catalog.rs
//! rustfmt --edition 2024 /tmp/catalog.rs

use smali::dex::DexFile;
use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::process::Command;
use zip::ZipArchive;

const CLASSES: &[&str] = &[
    "android.accounts.AccountManager",
    "android.app.AlarmManager",
    "android.app.AlertDialog",
    "android.app.DownloadManager",
    "android.app.NotificationChannel",
    "android.app.admin.DevicePolicyManager",
    "android.app.backup.BackupAgent",
    "android.app.job.JobInfo",
    "android.app.job.JobParameters",
    "android.content.ClipDescription",
    "android.content.ContentResolver",
    "android.content.ContentValues",
    "android.content.Context",
    "android.content.Intent",
    "android.content.pm.ActivityInfo",
    "android.content.pm.ApplicationInfo",
    "android.content.pm.ConfigurationInfo",
    "android.content.pm.PackageInfo",
    "android.content.pm.PackageInstaller",
    "android.content.pm.PackageInstaller$SessionInfo",
    "android.content.pm.PackageInstaller$SessionParams",
    "android.content.pm.PackageManager",
    "android.content.pm.ProviderInfo",
    "android.content.res.Resources",
    "android.graphics.ImageFormat",
    "android.graphics.fonts.FontStyle",
    "android.media.AudioDeviceInfo",
    "android.media.AudioTimestamp",
    "android.media.CamcorderProfile",
    "android.media.MediaCodecInfo$CodecProfileLevel",
    "android.media.MediaDescription",
    "android.media.MediaMuxer$OutputFormat",
    "android.media.PlaybackParams",
    "android.media.RingtoneManager",
    "android.opengl.EGLExt",
    "android.opengl.GLES30",
    "android.os.BatteryManager",
    "android.os.Build$VERSION_CODES",
    "android.os.Debug",
    "android.os.IBinder",
    "android.os.ParcelFileDescriptor",
    "android.os.PowerManager",
    "android.os.Process",
    "android.os.UserManager",
    "android.os.storage.StorageManager",
    "android.os.storage.StorageVolume",
    "android.preference.PreferenceActivity",
    "android.preference.PreferenceManager",
    "android.service.media.MediaBrowserService$BrowserRoot",
    "android.telephony.CarrierConfigManager",
    "android.text.Html",
    "android.text.format.DateUtils",
    "android.util.DisplayMetrics",
    "android.view.FrameMetrics",
    "android.view.Gravity",
    "android.view.Menu",
    "android.view.MotionEvent",
    "android.view.Surface",
    "android.view.TouchDelegate",
    "android.view.ViewGroup",
    "android.view.autofill.AutofillManager",
    "android.widget.AbsListView",
    "android.widget.ExpandableListView",
    "android.widget.RemoteViews",
];

type Fields = BTreeMap<String, BTreeSet<String>>;
type Table = BTreeMap<String, BTreeMap<(String, String), BTreeSet<u8>>>;

fn framework(path: &Path) -> Fields {
    let mut file = ZipArchive::new(File::open(path).unwrap()).unwrap();
    let mut bytes = Vec::new();
    file.by_name("classes.dex")
        .unwrap()
        .take(64 * 1024 * 1024)
        .read_to_end(&mut bytes)
        .unwrap();
    let mut dex = DexFile::from_bytes(&bytes).unwrap();
    let names = CLASSES
        .iter()
        .map(|name| descriptor(name))
        .collect::<BTreeSet<_>>();
    dex.class_defs.retain(|class| {
        let name = dex.strings[dex.types[class.class_idx]].to_string().unwrap();
        names.contains(&name)
    });
    let mut result = Fields::new();
    for class in dex.to_smali().unwrap() {
        let owner = class.name.as_jni_type();
        let fields = class.fields.into_iter().map(|f| f.name).collect();
        assert!(result.insert(owner, fields).is_none());
    }
    assert_eq!(names.len(), result.len(), "incomplete Shiraz framework");
    result
}

fn descriptor(name: &str) -> String {
    format!("L{};", name.replace('.', "/"))
}

fn constant(line: &str) -> Option<(&str, String)> {
    let (left, value) = line
        .strip_prefix("public static final ")?
        .strip_suffix(';')?
        .split_once(" = ")?;
    let (ty, key) = left.split_once(' ')?;
    let encoded = match ty {
        "int" => format!("Int({})", value.parse::<i32>().unwrap()),
        "long" => format!(
            "Long({})",
            value
                .strip_suffix('l')
                .or_else(|| value.strip_suffix('L'))
                .unwrap()
                .parse::<i64>()
                .unwrap()
        ),
        "java.lang.String" => {
            let text = value.strip_prefix('"').unwrap().strip_suffix('"').unwrap();
            assert!(
                text.is_ascii() && !text.contains('\\') && !text.contains('"'),
                "unsupported string for {key}"
            );
            format!("Text({text:?})")
        }
        _ => return None,
    };
    assert!(key.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_'));
    Some((key, encoded))
}

fn collect(table: &mut Table, base: &Fields, sdk: u8, path: &Path) {
    let file = ZipArchive::new(File::open(path).unwrap()).unwrap();
    let files = file.file_names().collect::<BTreeSet<_>>();
    let names = CLASSES
        .iter()
        .copied()
        .filter(|name| files.contains(format!("{}.class", name.replace('.', "/")).as_str()))
        .collect::<BTreeSet<_>>();
    let output = Command::new("javap")
        .args(["-constants", "-public", "-classpath"])
        .arg(path)
        .args(&names)
        .output()
        .expect("javap is required");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let listing = String::from_utf8(output.stdout).expect("javap must emit UTF-8");
    let mut owner = String::new();
    let mut seen = BTreeSet::new();
    let mut highest = 0;
    for line in listing.lines().map(str::trim) {
        if line.ends_with(" {") {
            let name = line
                .split_whitespace()
                .map(|w| w.split('<').next().unwrap())
                .find(|s| names.contains(*s))
                .expect("unexpected class");
            assert!(seen.insert(name));
            owner = descriptor(name);
            continue;
        }
        let Some((key, value)) = constant(line) else {
            continue;
        };
        if owner == "Landroid/os/Build$VERSION_CODES;" && key != "CUR_DEVELOPMENT" {
            let code = line
                .split_once(" = ")
                .unwrap()
                .1
                .trim_end_matches(';')
                .parse::<u8>()
                .unwrap();
            highest = highest.max(code);
        }
        if !base[&owner].contains(key) {
            let key = (key.to_string(), value);
            table
                .entry(owner.clone())
                .or_default()
                .entry(key)
                .or_default()
                .insert(sdk);
        }
    }
    assert_eq!(seen, names);
    assert_eq!(highest, sdk, "wrong SDK at {}", path.display());
}

fn main() {
    let paths = env::args_os().skip(1).collect::<Vec<_>>();
    assert_eq!(
        paths.len(),
        8,
        "supply the Shiraz framework and SDK platform jars for API 27 through 33"
    );
    let base = framework(Path::new(&paths[0]));
    let mut table = Table::new();
    for (level, jar) in (27..=33).zip(&paths[1..]) {
        collect(&mut table, &base, level, Path::new(jar));
    }
    println!("// SPDX-License-Identifier: GPL-3.0-only");
    println!("//! Public field values generated by examples/sdk_constants.rs.");
    println!("use super::{{Group,Owner,Value::*}};");
    println!("pub(super) const CLASSES:&[Owner]=&[");
    for (owner, fields) in table {
        let mut groups = BTreeMap::new();
        for (field, levels) in fields {
            let mut first = None;
            for api in 27..=34 {
                if levels.contains(&api) {
                    first.get_or_insert(api);
                } else if let Some(start) = first.take() {
                    groups
                        .entry((start, api - 1))
                        .or_insert_with(Vec::new)
                        .push(field.clone());
                }
            }
        }
        println!("Owner({owner:?}, &[");
        for ((first, last), fields) in groups {
            println!("Group({first}..={last}, &[");
            for (name, value) in fields {
                println!("({name:?}, {value}),");
            }
            println!("]),");
        }
        println!("]),");
    }
    println!("];");
}
