// SPDX-License-Identifier: GPL-3.0-only
//! SQLite `PackageRegistry` (`PRAGMA user_version = 20`, 19 tables, 1 index, 5 triggers,
//! UIDs `10000..=19999`, `flock` leases, enrollment, retirement, permissions, and policy).

#![forbid(unsafe_code)]

pub mod apk_signer;
pub mod components;
pub mod descriptors;
pub mod enroll;
pub mod error;
pub mod lease;
pub mod lifecycle;
pub mod migrations;
pub mod permissions;
pub mod schema;
pub mod uid;

pub use apk_signer::ApkSignerVerifier;
pub use components::{
    AuthorizedLauncher, AuthorizedReceiver, AuthorizedService, IntentFilterQuery, ProviderAccess,
    QueriedReceiver, ResolvedActivity, ResolvedProvider, authenticate_job_caller_tx,
    authorize_job_tx,
};
pub use descriptors::{
    AuthenticatorDescriptor, AuthenticatorOwner, SyncAdapterDescriptor, SyncAdapterOwner,
    inspect_authenticators, inspect_sync_adapters, reconcile_authenticator_owners_tx,
    reconcile_sync_adapter_owners_tx, selected_sync_adapters_tx,
};
pub use enroll::{
    EnrollOptions, EnrolledPackage, SignerVerifier, StaticSignerVerifier,
    UnconfiguredSignerVerifier, VerifiedApk,
};
pub use error::{RegistryError, Result};
pub use lease::{PackageIdentity, PackageLease, clear_verified_apk_cache};
pub use lifecycle::{HostPackageSummary, LookupEntry, LookupKey};
pub use migrations::current_boot_identity;
pub use permissions::{
    DynamicReceiverCandidate, PERMISSION_DENIED, PERMISSION_GRANTED, SIGNATURE_MATCH,
    SIGNATURE_NO_MATCH, SIGNATURE_UNKNOWN_PACKAGE, SubjectSelector,
};
pub use schema::{
    EnrolledManifest, MAX_BROKER_REPLY_BYTES, MAX_QUERY_RECORDS, MAX_STREAM_METADATA_BYTES,
    PackageRegistry, PackageRow, REGISTRY_SCHEMA_VERSION, manifest_version_code,
    parse_manifest_bool,
};
pub use uid::{MAX_APP_UID, MIN_APP_UID, validate_app_uid, validate_query_uid};
