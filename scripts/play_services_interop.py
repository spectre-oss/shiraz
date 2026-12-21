#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-only
"""Test Shiraz using independently generated microG AIDL clients, without a network or APK."""

import argparse
import os
import subprocess
import sys
import tempfile
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
REVISION = "998388eba3cc2e09deae4a5387c962e3fc6770e4"
INTERFACES = {
    "ads-identifier": ["ads/identifier/internal/IAdvertisingIdService"],
    "api": [
        "checkin/internal/ICheckinService",
        "appdatasearch/internal/IAppDataSearch",
        "appdatasearch/internal/ILightweightAppDataSearch",
        "appdatasearch/internal/ILightweightAppDataSearchCallbacks",
    ],
    "location": ["location/reporting/internal/IReportingService"],
    "basement": [
        "common/internal/IGmsServiceBroker",
        "common/internal/IGmsCallbacks",
        "dynamic/IObjectWrapper",
        "dynamite/IDynamiteLoader",
    ],
    "measurement-base": [
        f"measurement/api/internal/{name}"
        for name in (
            "IAppMeasurementDynamiteService",
            "IBundleReceiver",
            "IEventHandlerProxy",
            "IStringProvider",
            "IDynamiteUploadBatchesCallback",
        )
    ],
    "base": [
        "common/internal/service/ICommonService",
        "common/internal/service/ICommonCallbacks",
        "common/api/internal/IStatusCallback",
    ],
    "appset": ["appset/internal/IAppSetService", "appset/internal/IAppSetIdCallback"],
    "auth-blockstore": [
        f"auth/blockstore/internal/{name}"
        for name in (
            "IBlockstoreService",
            "IDeleteBytesCallback",
            "IGetAccessForPackageCallback",
            "IGetBlockstoreDataCallback",
            "IIsEndToEndEncryptionAvailableCallback",
            "IRetrieveBytesCallback",
            "ISetBlockstoreDataCallback",
            "IStoreBytesCallback",
        )
    ],
    "auth-workaccount": ["auth/account/IWorkAccountService", "auth/account/IWorkAccountCallback"],
    "oss-licenses": ["oss/licenses/IOSSLicenseService"],
    "vision": [
        "vision/barcode/internal/client/INativeBarcodeDetectorCreator",
        "vision/barcode/internal/client/INativeBarcodeDetector",
    ],
}
BASE = "com/google/android/gms"


def extract_parcelables(extract, source, generated):
    """Prepare microG's original objects and protocol constants for its SafeParcel processor."""
    basement = "play-services-basement/src/main"
    types = {
        "basement": [
            "common/internal/ConnectionInfo",
            "common/internal/GetServiceRequest",
            "common/internal/ValidateAccountRequest",
            "common/api/Status",
        ],
        "appset": ["appset/AppSetIdRequestParams", "appset/AppSetInfoParcel"],
        "base": ["common/data/DataHolder"],
        "api": [
            f"appdatasearch/{name}"
            for name in (
                "CorpusStatus",
                "PIMEUpdate",
                "PIMEUpdateResponse",
                "RequestIndexingSpecification",
                "SuggestSpecification",
                "SuggestionResults",
                "UsageInfo",
            )
        ],
        "location": [
            f"location/reporting/{name}"
            for name in (
                "OptInRequest",
                "ReportingState",
                "SendDataRequest",
                "UlrPrivateModeRequest",
                "UploadRequest",
                "UploadRequestResult",
            )
        ],
        "vision-common": ["vision/internal/FrameMetadataParcel"],
        "vision": [
            "vision/barcode/Barcode",
            "vision/barcode/internal/client/BarcodeDetectorOptions",
        ],
        "measurement-base": [
            "measurement/api/internal/InitializationParams",
            "measurement/api/internal/ScionActivityInfo",
        ],
        "auth-blockstore": [
            f"auth/blockstore/{name}"
            for name in (
                "AppRestoreInfo",
                "DeleteBytesRequest",
                "RetrieveBytesRequest",
                "RetrieveBytesResponse",
                "StoreBytesData",
            )
        ],
    }
    for module, names in types.items():
        for name in names:
            path = f"{BASE}/{name}"
            root = f"play-services-{module}/src/main"
            extract(f"{root}/aidl/{path}.aidl", source / (path + ".aidl"))
            extract(f"{root}/java/{path}.java", generated / (path + ".java"))
    # Only the default constant is used by the upstream request builder. Its
    # high-level Android task API is outside this Binder test.
    block = f"play-services-auth-blockstore/src/main/java/{BASE}/auth/blockstore"
    original = source / "BlockstoreClient.java"
    extract(f"{block}/BlockstoreClient.java", original)
    default_key = next(
        line
        for line in original.read_text().splitlines()
        if line.strip().startswith("String DEFAULT_BYTES_DATA_KEY =")
    )
    (generated / "BlockstoreClient.java").write_text(
        "package com.google.android.gms.auth.blockstore; interface BlockstoreClient {"
        + default_key
        + "}\n"
    )
    for name in (
        "org/microg/gms/common/Constants",
        "org/microg/gms/common/GmsService",
        "org/microg/gms/common/PublicApi",
        "org/microg/gms/common/Hide",
        "org/microg/gms/utils/ToStringHelper",
        "org/microg/safeparcel/AutoSafeParcelable",
        "org/microg/safeparcel/ReflectedSafeParcelableCreatorAndWriter",
        "org/microg/safeparcel/SafeParcelReflectionUtil",
        "org/microg/safeparcel/SafeParceled",
        f"{BASE}/common/api/Scope",
        f"{BASE}/common/api/Result",
        f"{BASE}/common/api/CommonStatusCodes",
        f"{BASE}/common/Feature",
        f"{BASE}/dynamic/ObjectWrapper",
        f"{BASE}/common/internal/safeparcel/AbstractSafeParcelable",
        f"{BASE}/common/internal/safeparcel/SafeParcelReader",
        f"{BASE}/common/internal/safeparcel/SafeParcelWriter",
        f"{BASE}/common/internal/safeparcel/SafeParcelable",
        f"{BASE}/common/internal/safeparcel/SafeParcelableCreatorAndWriter",
    ):
        extract(f"{basement}/java/{name}.java", generated / f"{name}.java")

    # Supply the build constant normally generated by Gradle and
    # source annotations, without requiring AndroidX or Gradle repositories.
    (generated / "BuildConfig.java").write_text(
        "package com.google.android.gms.common; public final class BuildConfig {"
        "public static final int VERSION_CODE = 252432000; }\n"
    )
    for name in ("NonNull", "Nullable", "Keep", "ColorInt"):
        (generated / f"{name}.java").write_text(
            f"package androidx.annotation; public @interface {name} {{}}\n"
        )


def extract_mlkit(extract, source, generated):
    module = "play-services-mlkit/barcode-scanning/src/main"
    package = "com/google/mlkit/vision/barcode"
    for name in (
        "Address",
        "Barcode",
        "BarcodeScannerOptions",
        "CalendarDateTime",
        "CalendarEvent",
        "ContactInfo",
        "DriverLicense",
        "Email",
        "GeoPoint",
        "ImageMetadata",
        "PersonName",
        "Phone",
        "Sms",
        "UrlBookmark",
        "WiFi",
    ):
        path = f"{package}/internal/{name}"
        extract(f"{module}/java/{path}.java", generated / (path + ".java"))
        if name in ("Barcode", "BarcodeScannerOptions", "ImageMetadata"):
            extract(f"{module}/aidl/{path}.aidl", source / (path + ".aidl"))
    interfaces = []
    for name in ("IBarcodeScannerCreator", "IBarcodeScanner"):
        path = f"{package}/aidls/{name}.aidl"
        extract(f"{module}/aidl/{path}", source / path)
        interfaces.append(source / path)
    return interfaces


def extract_wearable(args, extract, source, generated):
    """Include the original Wearable AIDL, response types and base callback."""
    module = "play-services-wearable/src/main"
    package = BASE + "/wearable"
    for name in (
        "AmsEntityUpdate",
        "AncsNotification",
        "Asset",
        "CapabilityInfo",
        "ConnectionConfiguration",
        "DataItem",
        "DataItemAsset",
        "MessageEvent",
        "Node",
    ):
        path = f"{package}/{name}.java"
        extract(f"{module}/java/{path}", generated / path)
    callbacks = "org/microg/gms/wearable/BaseWearableCallbacks.java"
    extract(f"{module}/java/{callbacks}", generated / callbacks)
    freezable = BASE + "/common/data/Freezable.java"
    extract(f"play-services-base/src/main/java/{freezable}", generated / freezable)
    interfaces = []
    for kind, target, suffix in (("aidl", source, ""), ("java", generated, "/internal")):
        prefix = f"{module}/{kind}/"
        filenames = subprocess.check_output(
            [
                "git",
                "-C",
                str(args.gmscore),
                "ls-tree",
                "-r",
                "--name-only",
                REVISION,
                "--",
                prefix + package + suffix,
            ],
            text=True,
        )
        for path in filenames.splitlines():
            if path.endswith("." + kind):
                destination = target / path.removeprefix(prefix)
                extract(path, destination)
                if kind == "aidl" and destination.stem.startswith("I"):
                    interfaces.append(destination)
    return interfaces


def extract_maps(args, extract, source, generated):
    """Compile the upstream Maps interfaces with their original model classes."""
    module = "play-services-maps/src/main"
    package = BASE + "/maps/"
    types = {
        "GoogleMapOptions",
        "StreetViewPanoramaOptions",
        "CameraUpdate",
        "CameraUpdateFactory",
        "StreetViewPanorama",
    }
    interfaces = []
    for kind, target in (("aidl", source), ("java", generated)):
        prefix = f"{module}/{kind}/"
        filenames = subprocess.check_output(
            [
                "git",
                "-C",
                str(args.gmscore),
                "ls-tree",
                "-r",
                "--name-only",
                REVISION,
                "--",
                prefix + package,
            ],
            text=True,
        )
        for path in filenames.splitlines():
            rel = path.removeprefix(prefix)
            dest = target / rel
            if kind == "java" and not rel.startswith(package + "model/") and dest.stem not in types:
                continue
            if dest.suffix == "." + kind and dest.stem != "package-info":
                extract(path, dest)
                if kind == "aidl" and dest.stem.startswith("I"):
                    interfaces.append(dest)
    # GoogleMapOptions references these generated resource IDs in its XML inflater.
    # This test constructs options directly and does not inflate app resources.
    (generated / "R.java").write_text(
        "package com.google.android.gms.maps; final class R { static final class styleable {"
        "static final int[] MapAttrs = {0}; static final int MapAttrs_mapType = 0; }}\n"
    )
    return interfaces


def generate_parcelables(args, extract, source, generated):
    processor = source / "SafeParcelProcessor.kt"
    extract(
        "safe-parcel-processor/src/main/kotlin/org/microg/safeparcel/SafeParcelProcessor.kt",
        processor,
    )
    jar = source / "processor.jar"
    subprocess.run([args.kotlinc, "-include-runtime", "-d", jar, processor], check=True)
    subprocess.run(
        [
            "javac",
            "--release",
            "8",
            "-proc:only",
            "-processorpath",
            jar,
            "-processor",
            "org.microg.safeparcel.SafeParcelProcessor",
            "-cp",
            ROOT / "build/framework/classes",
            "-s",
            generated,
            "-d",
            source,
            *sorted(generated.rglob("*.java")),
        ],
        check=True,
    )


def maps_apk(generated, work):
    """Build a throwaway APK without compiling against any Shiraz Java classes."""
    sys.path.insert(0, str(ROOT / "src"))
    from shiraz.host_layout import host_out_dir

    sdk = ROOT / ".deps/android-sdk"
    activity = ROOT / "tests/play-maps-apk"
    output = ROOT / "build/play-maps"
    output.mkdir(exist_ok=True)
    classes = work / "apk-classes"
    classes.mkdir()
    dex = work / "classes.dex"
    archive = work / "fixture.apk"
    subprocess.run(
        [
            "javac",
            "--release",
            "8",
            "-cp",
            sdk / "android.jar",
            "-d",
            classes,
            *sorted(generated.rglob("*.java")),
            activity / "MapsActivity.java",
        ],
        check=True,
    )
    dx = host_out_dir(ROOT / "context/art_standalone") / "bin/dx"
    subprocess.run(
        [dx, "--dex", "--min-sdk-version=27", "--output=" + str(dex), classes], check=True
    )
    subprocess.run(
        [
            sdk / "aapt2",
            "link",
            "-o",
            archive,
            "--manifest",
            activity / "AndroidManifest.xml",
            "-I",
            sdk / "android-resources-34.jar",
            "--version-code",
            "1",
        ],
        check=True,
    )
    with zipfile.ZipFile(archive, "a") as apk:
        apk.write(dex, "classes.dex")
    archive.replace(output / "fixture.apk")
    print("Built build/play-maps/fixture.apk")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--gmscore", type=Path, required=True, help="Local Git checkout of microg/GmsCore"
    )
    parser.add_argument("--aidl", default="aidl")
    parser.add_argument("--kotlinc", default="kotlinc")
    parser.add_argument(
        "--maps-apk",
        action="store_true",
        help="Build optional stock-SDK maps fixture with cached tools",
    )
    args = parser.parse_args()
    if not args.gmscore.is_dir():
        parser.error(f"provide a local GmsCore checkout containing commit {REVISION}")

    def extract(path, destination):
        # Read committed upstream files, never local modifications. Original
        # license notices are preserved. No source enters the runtime build.
        source = subprocess.check_output(
            ["git", "-C", str(args.gmscore), "show", f"{REVISION}:{path}"]
        )
        destination.parent.mkdir(exist_ok=True, parents=True)
        destination.write_bytes(source)

    with tempfile.TemporaryDirectory(dir=ROOT / "build", prefix="microg-client-") as work:
        source = Path(work) / "src"
        generated = Path(work) / "gen"
        generated.mkdir()
        license_path = BASE + "/oss/licenses/License"
        module = "play-services-oss-licenses/src/main"
        extract(f"{module}/aidl/{license_path}.aidl", source / (license_path + ".aidl"))
        extract(f"{module}/java/{license_path}.java", generated / "License.java")
        extract_parcelables(extract, source, generated)
        interfaces = extract_wearable(args, extract, source, generated)
        interfaces.extend(extract_mlkit(extract, source, generated))
        interfaces.extend(extract_maps(args, extract, source, generated))
        # Some contracts use these SDK types without imports. Declare them as
        # preprocessed framework types, as an Android SDK build would.
        framework = source / "framework.aidl"
        framework.write_text(
            "parcelable android.os.Bundle;\nparcelable android.content.Intent;\n"
            "parcelable android.accounts.Account;\n"
            "parcelable android.graphics.Bitmap;\nparcelable android.location.Location;\n"
            "parcelable android.net.Uri;\nparcelable android.os.ParcelFileDescriptor;\n"
        )
        for module, types in INTERFACES.items():
            for name in types:
                path = f"{BASE}/{name}.aidl"
                extract(f"play-services-{module}/src/main/aidl/{path}", source / path)
                interfaces.append(source / path)
        for interface in interfaces:
            subprocess.run(
                [
                    args.aidl,
                    "--lang=java",
                    "-p",
                    framework,
                    "-o",
                    generated,
                    "-I",
                    source,
                    interface,
                ],
                check=True,
            )
        generate_parcelables(args, extract, source, generated)
        if args.maps_apk:
            maps_apk(generated, Path(work))
        command = [
            sys.executable,
            ROOT / "scripts/java_framework_smoke.py",
            "shiraz.runtime.gms.PlayMicrogSmoke",
            "--support",
            "PlayServicesSmoke",
            "--support",
            "LocationServicesSmoke",
            "--support",
            "PlayBarcodeSmoke",
            "--marker",
            "PLAY_MICROG_CLIENT_OK",
            "--framework-res",
            "build/framework-res/framework-res.apk",
        ]
        for path in sorted(generated.rglob("*.java")):
            command.extend(["--generated", path])
        subprocess.run(
            command, check=True, cwd=ROOT, env=dict(os.environ, SHIRAZ_INTERNAL_GOOGLE_SERVICES="1")
        )


if __name__ == "__main__":
    main()
