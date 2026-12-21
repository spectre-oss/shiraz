// SPDX-License-Identifier: GPL-3.0-only
//! # Android API reference for Rust callers
//!
//! This index covers the names in the Shiraz headers and the additional names
//! in scripts/audit_ndk_apis.py, the EGL shim and GLES bridges. These APIs
//! are for Rust callers. There is no
//! native ABI, JNI, APK entry point or binary compatibility guarantee. A row is
//! a cross-reference. Native devices and services require separate testing.
//!
//! * **Rust** uses a Rust function, trait, value or field.
//! * **Ownership** uses Rust construction, cloning, borrowing or destruction.
//! * **Local** handles state inside the process or takes input from a Rust host.
//! * **CPU** provides software processing with no GPU or hardware driver.
//! * **Limited** covers a subset or returns backend-specific information.
//! * **Provider** describes a service that requires an external Rust implementation.
//! * **No JNI** identifies a Java conversion omitted by design. The link gives the Rust type or constructor.
//! * **Identifier** names an interface. Query the engine for availability.
//!
//! Links are relative to the shiraz_ndk crate unless they refer to the standard
//! library. Mutable fields replace setter and getter pairs. For fields, use the
//! corresponding constructor or access method to obtain the containing object.
//!
//! ## Local Binder and parcels
//!
//! Transactions dispatch to a Rust service on the calling thread. Thread pool settings track state only. The local process has no remote peer or Java object table.
//!
//! | Android name | Rust API | Boundary | Notes |
//! |---|---|---|---|
//! | `ABinderProcess_isThreadPoolStarted` | [`binder::Process::is_started`](crate::binder::Process::is_started) | Local | |
//! | `ABinderProcess_joinThreadPool` | [`binder::Process::join`](crate::binder::Process::join) | Local | |
//! | `ABinderProcess_setThreadPoolMaxThreadCount` | [`binder::Process::set_max_threads`](crate::binder::Process::set_max_threads) | Local | |
//! | `ABinderProcess_startThreadPool` | [`binder::Process::start`](crate::binder::Process::start) | Local | |
//! | `AIBinder_Class_define` | [`binder::BinderClass::new`](crate::binder::BinderClass::new) | Local | |
//! | `AIBinder_Class_disableInterfaceTokenHeader` | [`binder::BinderClass::disable_interface_token_header`](crate::binder::BinderClass::disable_interface_token_header) | Local | |
//! | `AIBinder_Class_getDescriptor` | [`binder::BinderClass.descriptor`](crate::binder::BinderClass#structfield.descriptor) | Local | |
//! | `AIBinder_Class_setOnDump` | [`binder::Service::dump`](crate::binder::Service::dump) | Local | |
//! | `AIBinder_DeathRecipient_delete` | [`std::mem::drop`] | Ownership | |
//! | `AIBinder_DeathRecipient_new` | [`binder::DeathRecipient::new`](crate::binder::DeathRecipient::new) | Local | |
//! | `AIBinder_DeathRecipient_setOnUnlinked` | [`binder::DeathRecipient::set_on_unlinked`](crate::binder::DeathRecipient::set_on_unlinked) | Local | |
//! | `AIBinder_Weak_clone` | [`std::clone::Clone::clone`] | Ownership | |
//! | `AIBinder_Weak_delete` | [`std::mem::drop`] | Ownership | |
//! | `AIBinder_Weak_new` | [`binder::Binder::downgrade`](crate::binder::Binder::downgrade) | Local | |
//! | `AIBinder_Weak_promote` | [`binder::WeakBinder::promote`](crate::binder::WeakBinder::promote) | Local | |
//! | `AIBinder_associateClass` | [`binder::Binder::associate_class`](crate::binder::Binder::associate_class) | Local | |
//! | `AIBinder_debugGetRefCount` | [`binder::Binder::strong_count`](crate::binder::Binder::strong_count) | Local | |
//! | `AIBinder_decStrong` | [`std::mem::drop`] | Ownership | |
//! | `AIBinder_dump` | [`binder::Service::dump`](crate::binder::Service::dump) | Local | |
//! | `AIBinder_fromJavaBinder` | [`binder::Binder`](crate::binder::Binder) | No JNI | Use a Rust Binder directly. |
//! | `AIBinder_getCallingPid` | [`binder::Process::calling_pid`](crate::binder::Process::calling_pid) | Local | |
//! | `AIBinder_getCallingUid` | [`binder::Process::calling_uid`](crate::binder::Process::calling_uid) | Local | Linux process status, otherwise unsupported. |
//! | `AIBinder_getClass` | [`binder::Binder::class`](crate::binder::Binder::class) | Local | |
//! | `AIBinder_getUserData` | [`binder::Binder::service`](crate::binder::Binder::service) | Local | |
//! | `AIBinder_incStrong` | [`std::clone::Clone::clone`] | Ownership | |
//! | `AIBinder_isAlive` | [`binder::WeakBinder::is_alive`](crate::binder::WeakBinder::is_alive) | Local | |
//! | `AIBinder_isRemote` | [`binder::Binder::is_remote`](crate::binder::Binder::is_remote) | Local | |
//! | `AIBinder_linkToDeath` | [`binder::Binder::link_to_death`](crate::binder::Binder::link_to_death) | Local | |
//! | `AIBinder_new` | [`binder::Binder::new`](crate::binder::Binder::new) | Local | |
//! | `AIBinder_ping` | [`binder::Binder::ping`](crate::binder::Binder::ping) | Local | |
//! | `AIBinder_prepareTransaction` | [`binder::Binder::prepare_transaction`](crate::binder::Binder::prepare_transaction) | Local | |
//! | `AIBinder_toJavaBinder` | [`binder::Binder`](crate::binder::Binder) | No JNI | Use a Rust Binder directly. |
//! | `AIBinder_transact` | [`binder::Binder::transact`](crate::binder::Binder::transact) | Local | |
//! | `AIBinder_unlinkToDeath` | [`binder::Binder::unlink_to_death`](crate::binder::Binder::unlink_to_death) | Local | |
//! | `AParcel_create` | [`binder::Parcel::new`](crate::binder::Parcel::new) | Rust | |
//! | `AParcel_delete` | [`std::mem::drop`] | Ownership | |
//! | `AParcel_getDataPosition` | [`binder::Parcel::position`](crate::binder::Parcel::position) | Rust | |
//! | `AParcel_getDataSize` | [`binder::Parcel::size`](crate::binder::Parcel::size) | Rust | |
//! | `AParcel_readBool` | [`binder::Parcel::read_bool`](crate::binder::Parcel::read_bool) | Rust | |
//! | `AParcel_readByte` | [`binder::Parcel::read_byte`](crate::binder::Parcel::read_byte) | Rust | |
//! | `AParcel_readByteArray` | [`binder::Parcel::read_bytes`](crate::binder::Parcel::read_bytes) | Rust | |
//! | `AParcel_readChar` | [`binder::Parcel::read_char`](crate::binder::Parcel::read_char) | Rust | |
//! | `AParcel_readDouble` | [`binder::Parcel::read_double`](crate::binder::Parcel::read_double) | Rust | |
//! | `AParcel_readFloat` | [`binder::Parcel::read_float`](crate::binder::Parcel::read_float) | Rust | |
//! | `AParcel_readInt32` | [`binder::Parcel::read_i32`](crate::binder::Parcel::read_i32) | Rust | |
//! | `AParcel_readInt32Array` | [`binder::Parcel::read_i32_array`](crate::binder::Parcel::read_i32_array) | Rust | |
//! | `AParcel_readInt64` | [`binder::Parcel::read_i64`](crate::binder::Parcel::read_i64) | Rust | |
//! | `AParcel_readParcelFileDescriptor` | [`binder::Parcel::read_fd`](crate::binder::Parcel::read_fd) | Local | Cloned Rust file. |
//! | `AParcel_readStatusHeader` | [`binder::Parcel::read_status`](crate::binder::Parcel::read_status) | Rust | |
//! | `AParcel_readString` | [`binder::Parcel::read_string`](crate::binder::Parcel::read_string) | Rust | |
//! | `AParcel_readStrongBinder` | [`binder::Parcel::read_binder`](crate::binder::Parcel::read_binder) | Local | |
//! | `AParcel_readUint32` | [`binder::Parcel::read_u32`](crate::binder::Parcel::read_u32) | Rust | |
//! | `AParcel_readUint64` | [`binder::Parcel::read_u64`](crate::binder::Parcel::read_u64) | Rust | |
//! | `AParcel_setDataPosition` | [`binder::Parcel::set_position`](crate::binder::Parcel::set_position) | Rust | |
//! | `AParcel_writeBool` | [`binder::Parcel::write_bool`](crate::binder::Parcel::write_bool) | Rust | |
//! | `AParcel_writeByte` | [`binder::Parcel::write_byte`](crate::binder::Parcel::write_byte) | Rust | |
//! | `AParcel_writeByteArray` | [`binder::Parcel::write_bytes`](crate::binder::Parcel::write_bytes) | Rust | |
//! | `AParcel_writeChar` | [`binder::Parcel::write_char`](crate::binder::Parcel::write_char) | Rust | |
//! | `AParcel_writeDouble` | [`binder::Parcel::write_double`](crate::binder::Parcel::write_double) | Rust | |
//! | `AParcel_writeFloat` | [`binder::Parcel::write_float`](crate::binder::Parcel::write_float) | Rust | |
//! | `AParcel_writeInt32` | [`binder::Parcel::write_i32`](crate::binder::Parcel::write_i32) | Rust | |
//! | `AParcel_writeInt32Array` | [`binder::Parcel::write_i32_array`](crate::binder::Parcel::write_i32_array) | Rust | |
//! | `AParcel_writeInt64` | [`binder::Parcel::write_i64`](crate::binder::Parcel::write_i64) | Rust | |
//! | `AParcel_writeParcelFileDescriptor` | [`binder::Parcel::write_fd`](crate::binder::Parcel::write_fd) | Local | Cloned Rust file. |
//! | `AParcel_writeStatusHeader` | [`binder::Parcel::write_status`](crate::binder::Parcel::write_status) | Rust | |
//! | `AParcel_writeString` | [`binder::Parcel::write_string`](crate::binder::Parcel::write_string) | Rust | |
//! | `AParcel_writeStrongBinder` | [`binder::Parcel::write_binder`](crate::binder::Parcel::write_binder) | Local | |
//! | `AParcel_writeUint32` | [`binder::Parcel::write_u32`](crate::binder::Parcel::write_u32) | Rust | |
//! | `AParcel_writeUint64` | [`binder::Parcel::write_u64`](crate::binder::Parcel::write_u64) | Rust | |
//! | `AStatus_delete` | [`std::mem::drop`] | Ownership | |
//! | `AStatus_deleteDescription` | [`std::mem::drop`] | Ownership | |
//! | `AStatus_fromExceptionCode` | [`binder::Status::from_exception`](crate::binder::Status::from_exception) | Rust | |
//! | `AStatus_fromExceptionCodeWithMessage` | [`binder::Status::from_exception`](crate::binder::Status::from_exception) | Rust | |
//! | `AStatus_fromServiceSpecificError` | [`binder::Status::service_error`](crate::binder::Status::service_error) | Rust | |
//! | `AStatus_fromServiceSpecificErrorWithMessage` | [`binder::Status::service_error`](crate::binder::Status::service_error) | Rust | |
//! | `AStatus_fromStatus` | [`binder::Status::from_status`](crate::binder::Status::from_status) | Rust | |
//! | `AStatus_getDescription` | [`std::string::ToString::to_string`] | Rust | |
//! | `AStatus_getExceptionCode` | [`binder::Status.exception`](crate::binder::Status#structfield.exception) | Rust | |
//! | `AStatus_getMessage` | [`binder::Status.message`](crate::binder::Status#structfield.message) | Rust | |
//! | `AStatus_getServiceSpecificError` | [`binder::Status.service_specific`](crate::binder::Status#structfield.service_specific) | Rust | |
//! | `AStatus_getStatus` | [`binder::Status.status`](crate::binder::Status#structfield.status) | Rust | |
//! | `AStatus_isOk` | [`binder::Status::is_ok`](crate::binder::Status::is_ok) | Rust | |
//! | `AStatus_newOk` | [`std::default::Default::default`] | Ownership | |
//!
//! ## Neural networks
//!
//! The local CPU executes the operations defined by Shiraz. Memory is an owned snapshot. Use a checked slice of Memory for a byte range. The event from start_compute holds the completed synchronous result.
//!
//! | Android name | Rust API | Boundary | Notes |
//! |---|---|---|---|
//! | `ANeuralNetworksBurst_create` | [`nnapi::Program::burst`](crate::nnapi::Program::burst) | CPU | |
//! | `ANeuralNetworksBurst_free` | [`std::mem::drop`] | Ownership | |
//! | `ANeuralNetworksCompilation_create` | [`nnapi::Compilation::new`](crate::nnapi::Compilation::new) | CPU | |
//! | `ANeuralNetworksCompilation_createForDevices` | [`nnapi::Compilation::for_devices`](crate::nnapi::Compilation::for_devices) | CPU | |
//! | `ANeuralNetworksCompilation_finish` | [`nnapi::Compilation::finish`](crate::nnapi::Compilation::finish) | CPU | |
//! | `ANeuralNetworksCompilation_free` | [`std::mem::drop`] | Ownership | |
//! | `ANeuralNetworksCompilation_setCaching` | [`nnapi::Compilation.cache`](crate::nnapi::Compilation#structfield.cache) | Local | Configuration only. No disk cache. |
//! | `ANeuralNetworksCompilation_setPreference` | [`nnapi::Compilation.preference`](crate::nnapi::Compilation#structfield.preference) | CPU | |
//! | `ANeuralNetworksCompilation_setPriority` | [`nnapi::Compilation.priority`](crate::nnapi::Compilation#structfield.priority) | CPU | |
//! | `ANeuralNetworksDevice_getFeatureLevel` | [`nnapi::Device::feature_level`](crate::nnapi::Device::feature_level) | CPU | |
//! | `ANeuralNetworksDevice_getName` | [`nnapi::Device::name`](crate::nnapi::Device::name) | CPU | |
//! | `ANeuralNetworksDevice_getType` | [`nnapi::Device::Cpu`](crate::nnapi::Device::Cpu) | CPU | |
//! | `ANeuralNetworksDevice_getVersion` | [`nnapi::Device::version`](crate::nnapi::Device::version) | CPU | |
//! | `ANeuralNetworksDevice_wait` | [`nnapi::Device::wait`](crate::nnapi::Device::wait) | CPU | |
//! | `ANeuralNetworksEvent_free` | [`std::mem::drop`] | Ownership | |
//! | `ANeuralNetworksEvent_wait` | [`nnapi::Event::wait`](crate::nnapi::Event::wait) | CPU | |
//! | `ANeuralNetworksExecution_burstCompute` | [`nnapi::Execution::burst_compute`](crate::nnapi::Execution::burst_compute) | CPU | |
//! | `ANeuralNetworksExecution_compute` | [`nnapi::Execution::compute`](crate::nnapi::Execution::compute) | CPU | |
//! | `ANeuralNetworksExecution_create` | [`nnapi::Program::execution`](crate::nnapi::Program::execution) | CPU | |
//! | `ANeuralNetworksExecution_free` | [`std::mem::drop`] | Ownership | |
//! | `ANeuralNetworksExecution_getOutputOperandDimensions` | [`nnapi::Tensor::shape`](crate::nnapi::Tensor::shape) | CPU | Read the output tensor shape or its length. |
//! | `ANeuralNetworksExecution_getOutputOperandRank` | [`nnapi::Tensor::shape`](crate::nnapi::Tensor::shape) | CPU | Read the output tensor shape or its length. |
//! | `ANeuralNetworksExecution_setInput` | [`nnapi::Execution::set_input`](crate::nnapi::Execution::set_input) | CPU | |
//! | `ANeuralNetworksExecution_setInputFromMemory` | [`nnapi::Execution::set_input_bytes`](crate::nnapi::Execution::set_input_bytes) | CPU | |
//! | `ANeuralNetworksExecution_setOutput` | [`nnapi::Execution::set_output`](crate::nnapi::Execution::set_output) | CPU | |
//! | `ANeuralNetworksExecution_setOutputFromMemory` | [`nnapi::Execution::set_output`](crate::nnapi::Execution::set_output) | CPU | |
//! | `ANeuralNetworksExecution_startCompute` | [`nnapi::Execution::start_compute`](crate::nnapi::Execution::start_compute) | CPU | |
//! | `ANeuralNetworksMemory_createFromAHardwareBuffer` | [`nnapi::Memory::from_hardware_buffer`](crate::nnapi::Memory::from_hardware_buffer) | CPU | |
//! | `ANeuralNetworksMemory_createFromFd` | [`nnapi::Memory::from_reader`](crate::nnapi::Memory::from_reader) | CPU | |
//! | `ANeuralNetworksMemory_free` | [`std::mem::drop`] | Ownership | |
//! | `ANeuralNetworksModel_addOperand` | [`nnapi::Model::add_operand`](crate::nnapi::Model::add_operand) | CPU | |
//! | `ANeuralNetworksModel_addOperation` | [`nnapi::Model::add_operation`](crate::nnapi::Model::add_operation) | CPU | |
//! | `ANeuralNetworksModel_create` | [`nnapi::Model`](crate::nnapi::Model) | Ownership | Construct with Default. |
//! | `ANeuralNetworksModel_finish` | [`nnapi::Model::finish`](crate::nnapi::Model::finish) | CPU | |
//! | `ANeuralNetworksModel_free` | [`std::mem::drop`] | Ownership | |
//! | `ANeuralNetworksModel_getSupportedOperationsForDevices` | [`nnapi::Model::supported_operations`](crate::nnapi::Model::supported_operations) | CPU | |
//! | `ANeuralNetworksModel_identifyInputsAndOutputs` | [`nnapi::Model::identify_inputs_and_outputs`](crate::nnapi::Model::identify_inputs_and_outputs) | CPU | |
//! | `ANeuralNetworksModel_relaxComputationFloat32toFloat16` | [`nnapi::Model::relax_fp16`](crate::nnapi::Model::relax_fp16) | Local | Records permission to relax precision. |
//! | `ANeuralNetworksModel_setOperandValue` | [`nnapi::Model::set_operand_value`](crate::nnapi::Model::set_operand_value) | CPU | |
//! | `ANeuralNetworksModel_setOperandValueFromMemory` | [`nnapi::Model::set_operand_bytes`](crate::nnapi::Model::set_operand_bytes) | CPU | |
//! | `ANeuralNetworks_getDevice` | [`nnapi::Device::ALL`](crate::nnapi::Device::ALL) | CPU | |
//! | `ANeuralNetworks_getDeviceCount` | [`nnapi::Device::ALL`](crate::nnapi::Device::ALL) | CPU | |
//! | `ANeuralNetworks_getRuntimeFeatureLevel` | [`nnapi::FEATURE_LEVEL`](crate::nnapi::FEATURE_LEVEL) | CPU | |
//!
//! ## Assets and configuration
//!
//! Read assets from a stable directory or from memory with [`assets::AssetManager::from_entries`](crate::assets::AssetManager::from_entries). Asset implements Read and Seek. Configuration values are public, typed Rust fields.
//!
//! | Android name | Rust API | Boundary | Notes |
//! |---|---|---|---|
//! | `AAssetDir_close` | [`std::mem::drop`] | Ownership | |
//! | `AAssetDir_getNextFileName` | [`std::iter::Iterator::next`] | Rust | |
//! | `AAssetDir_rewind` | [`assets::AssetDir::rewind`](crate::assets::AssetDir::rewind) | Rust | |
//! | `AAssetManager_fromJava` | [`assets::AssetManager::from_dir`](crate::assets::AssetManager::from_dir) | No JNI | Supply a directory or in-memory entries. |
//! | `AAssetManager_open` | [`assets::AssetManager::open`](crate::assets::AssetManager::open) | Rust | |
//! | `AAssetManager_openDir` | [`assets::AssetManager::open_dir`](crate::assets::AssetManager::open_dir) | Rust | |
//! | `AAsset_close` | [`std::mem::drop`] | Ownership | |
//! | `AAsset_getBuffer` | [`assets::Asset::as_bytes`](crate::assets::Asset::as_bytes) | Rust | |
//! | `AAsset_getLength` | [`assets::Asset::len`](crate::assets::Asset::len) | Rust | |
//! | `AAsset_getLength64` | [`assets::Asset::len`](crate::assets::Asset::len) | Rust | |
//! | `AAsset_getRemainingLength` | [`assets::Asset::remaining`](crate::assets::Asset::remaining) | Rust | |
//! | `AAsset_getRemainingLength64` | [`assets::Asset::remaining`](crate::assets::Asset::remaining) | Rust | |
//! | `AAsset_isAllocated` | [`assets::Asset::is_allocated`](crate::assets::Asset::is_allocated) | Rust | |
//! | `AAsset_openFileDescriptor` | [`assets::Asset::file_range`](crate::assets::Asset::file_range) | Rust | |
//! | `AAsset_openFileDescriptor64` | [`assets::Asset::file_range`](crate::assets::Asset::file_range) | Rust | |
//! | `AAsset_read` | [`std::io::Read::read`] | Rust | |
//! | `AAsset_seek` | [`std::io::Seek::seek`] | Rust | |
//! | `AAsset_seek64` | [`std::io::Seek::seek`] | Rust | |
//! | `AConfiguration_copy` | [`std::clone::Clone::clone`] | Ownership | |
//! | `AConfiguration_delete` | [`std::mem::drop`] | Ownership | |
//! | `AConfiguration_diff` | [`configuration::Configuration::diff`](crate::configuration::Configuration::diff) | Rust | |
//! | `AConfiguration_fromAssetManager` | [`assets::AssetManager.configuration`](crate::assets::AssetManager#structfield.configuration) | Rust | |
//! | `AConfiguration_getCountry` | [`configuration::Configuration.country`](crate::configuration::Configuration#structfield.country) | Rust | |
//! | `AConfiguration_getDensity` | [`configuration::Configuration.density`](crate::configuration::Configuration#structfield.density) | Rust | |
//! | `AConfiguration_getKeyboard` | [`configuration::Configuration.keyboard`](crate::configuration::Configuration#structfield.keyboard) | Rust | |
//! | `AConfiguration_getKeysHidden` | [`configuration::Configuration.keys_hidden`](crate::configuration::Configuration#structfield.keys_hidden) | Rust | |
//! | `AConfiguration_getLanguage` | [`configuration::Configuration.language`](crate::configuration::Configuration#structfield.language) | Rust | |
//! | `AConfiguration_getLayoutDirection` | [`configuration::Configuration.layout_direction`](crate::configuration::Configuration#structfield.layout_direction) | Rust | |
//! | `AConfiguration_getMcc` | [`configuration::Configuration.mcc`](crate::configuration::Configuration#structfield.mcc) | Rust | |
//! | `AConfiguration_getMnc` | [`configuration::Configuration.mnc`](crate::configuration::Configuration#structfield.mnc) | Rust | |
//! | `AConfiguration_getNavHidden` | [`configuration::Configuration.nav_hidden`](crate::configuration::Configuration#structfield.nav_hidden) | Rust | |
//! | `AConfiguration_getNavigation` | [`configuration::Configuration.navigation`](crate::configuration::Configuration#structfield.navigation) | Rust | |
//! | `AConfiguration_getOrientation` | [`configuration::Configuration.orientation`](crate::configuration::Configuration#structfield.orientation) | Rust | |
//! | `AConfiguration_getScreenHeightDp` | [`configuration::Configuration.screen_height_dp`](crate::configuration::Configuration#structfield.screen_height_dp) | Rust | |
//! | `AConfiguration_getScreenLong` | [`configuration::Configuration.screen_long`](crate::configuration::Configuration#structfield.screen_long) | Rust | |
//! | `AConfiguration_getScreenRound` | [`configuration::Configuration.screen_round`](crate::configuration::Configuration#structfield.screen_round) | Rust | |
//! | `AConfiguration_getScreenSize` | [`configuration::Configuration.screen_size`](crate::configuration::Configuration#structfield.screen_size) | Rust | |
//! | `AConfiguration_getScreenWidthDp` | [`configuration::Configuration.screen_width_dp`](crate::configuration::Configuration#structfield.screen_width_dp) | Rust | |
//! | `AConfiguration_getSdkVersion` | [`configuration::Configuration.sdk_version`](crate::configuration::Configuration#structfield.sdk_version) | Rust | |
//! | `AConfiguration_getSmallestScreenWidthDp` | [`configuration::Configuration.smallest_screen_width_dp`](crate::configuration::Configuration#structfield.smallest_screen_width_dp) | Rust | |
//! | `AConfiguration_getTouchscreen` | [`configuration::Configuration.touchscreen`](crate::configuration::Configuration#structfield.touchscreen) | Rust | |
//! | `AConfiguration_getUiModeNight` | [`configuration::Configuration.ui_mode_night`](crate::configuration::Configuration#structfield.ui_mode_night) | Rust | |
//! | `AConfiguration_getUiModeType` | [`configuration::Configuration.ui_mode_type`](crate::configuration::Configuration#structfield.ui_mode_type) | Rust | |
//! | `AConfiguration_new` | [`configuration::Configuration`](crate::configuration::Configuration) | Ownership | Construct with Default. |
//! | `AConfiguration_setCountry` | [`configuration::Configuration.country`](crate::configuration::Configuration#structfield.country) | Rust | |
//! | `AConfiguration_setDensity` | [`configuration::Configuration.density`](crate::configuration::Configuration#structfield.density) | Rust | |
//! | `AConfiguration_setKeyboard` | [`configuration::Configuration.keyboard`](crate::configuration::Configuration#structfield.keyboard) | Rust | |
//! | `AConfiguration_setKeysHidden` | [`configuration::Configuration.keys_hidden`](crate::configuration::Configuration#structfield.keys_hidden) | Rust | |
//! | `AConfiguration_setLanguage` | [`configuration::Configuration.language`](crate::configuration::Configuration#structfield.language) | Rust | |
//! | `AConfiguration_setLayoutDirection` | [`configuration::Configuration.layout_direction`](crate::configuration::Configuration#structfield.layout_direction) | Rust | |
//! | `AConfiguration_setMcc` | [`configuration::Configuration.mcc`](crate::configuration::Configuration#structfield.mcc) | Rust | |
//! | `AConfiguration_setMnc` | [`configuration::Configuration.mnc`](crate::configuration::Configuration#structfield.mnc) | Rust | |
//! | `AConfiguration_setNavHidden` | [`configuration::Configuration.nav_hidden`](crate::configuration::Configuration#structfield.nav_hidden) | Rust | |
//! | `AConfiguration_setNavigation` | [`configuration::Configuration.navigation`](crate::configuration::Configuration#structfield.navigation) | Rust | |
//! | `AConfiguration_setOrientation` | [`configuration::Configuration.orientation`](crate::configuration::Configuration#structfield.orientation) | Rust | |
//! | `AConfiguration_setScreenHeightDp` | [`configuration::Configuration.screen_height_dp`](crate::configuration::Configuration#structfield.screen_height_dp) | Rust | |
//! | `AConfiguration_setScreenLong` | [`configuration::Configuration.screen_long`](crate::configuration::Configuration#structfield.screen_long) | Rust | |
//! | `AConfiguration_setScreenRound` | [`configuration::Configuration.screen_round`](crate::configuration::Configuration#structfield.screen_round) | Rust | |
//! | `AConfiguration_setScreenSize` | [`configuration::Configuration.screen_size`](crate::configuration::Configuration#structfield.screen_size) | Rust | |
//! | `AConfiguration_setScreenWidthDp` | [`configuration::Configuration.screen_width_dp`](crate::configuration::Configuration#structfield.screen_width_dp) | Rust | |
//! | `AConfiguration_setSdkVersion` | [`configuration::Configuration.sdk_version`](crate::configuration::Configuration#structfield.sdk_version) | Rust | |
//! | `AConfiguration_setSmallestScreenWidthDp` | [`configuration::Configuration.smallest_screen_width_dp`](crate::configuration::Configuration#structfield.smallest_screen_width_dp) | Rust | |
//! | `AConfiguration_setTouchscreen` | [`configuration::Configuration.touchscreen`](crate::configuration::Configuration#structfield.touchscreen) | Rust | |
//! | `AConfiguration_setUiModeNight` | [`configuration::Configuration.ui_mode_night`](crate::configuration::Configuration#structfield.ui_mode_night) | Rust | |
//! | `AConfiguration_setUiModeType` | [`configuration::Configuration.ui_mode_type`](crate::configuration::Configuration#structfield.ui_mode_type) | Rust | |
//!
//! ## Native activities and input
//!
//! Rust activity state is observable by the host. Event samples own their pointer arrays. Motion axes 0 and 1 return translated X and Y. Raw axes bypass the offset.
//!
//! | Android name | Rust API | Boundary | Notes |
//! |---|---|---|---|
//! | `AInputEvent_getDeviceId` | [`input::EventInfo.device_id`](crate::input::EventInfo#structfield.device_id) | Rust | |
//! | `AInputEvent_getSource` | [`input::EventInfo.source`](crate::input::EventInfo#structfield.source) | Rust | |
//! | `AInputEvent_getType` | [`input::InputEvent::event_type`](crate::input::InputEvent::event_type) | Rust | |
//! | `AInputEvent_release` | [`std::mem::drop`] | Ownership | |
//! | `AInputQueue_attachLooper` | [`input::InputQueue::attach`](crate::input::InputQueue::attach) | Rust | |
//! | `AInputQueue_detachLooper` | [`input::InputQueue::detach`](crate::input::InputQueue::detach) | Rust | |
//! | `AInputQueue_finishEvent` | [`input::InputQueue::finish`](crate::input::InputQueue::finish) | Rust | |
//! | `AInputQueue_getEvent` | [`input::InputQueue::get_event`](crate::input::InputQueue::get_event) | Rust | |
//! | `AInputQueue_hasEvents` | [`input::InputQueue::has_events`](crate::input::InputQueue::has_events) | Rust | |
//! | `AInputQueue_preDispatchEvent` | [`input::InputQueue::pre_dispatch`](crate::input::InputQueue::pre_dispatch) | Rust | |
//! | `AKeyEvent_getAction` | [`input::EventInfo.action`](crate::input::EventInfo#structfield.action) | Rust | |
//! | `AKeyEvent_getDownTime` | [`input::EventInfo.down_time`](crate::input::EventInfo#structfield.down_time) | Rust | |
//! | `AKeyEvent_getEventTime` | [`input::EventInfo.event_time`](crate::input::EventInfo#structfield.event_time) | Rust | |
//! | `AKeyEvent_getFlags` | [`input::EventInfo.flags`](crate::input::EventInfo#structfield.flags) | Rust | |
//! | `AKeyEvent_getKeyCode` | [`input::KeyEvent.key_code`](crate::input::KeyEvent#structfield.key_code) | Rust | |
//! | `AKeyEvent_getMetaState` | [`input::EventInfo.meta_state`](crate::input::EventInfo#structfield.meta_state) | Rust | |
//! | `AKeyEvent_getRepeatCount` | [`input::KeyEvent.repeat_count`](crate::input::KeyEvent#structfield.repeat_count) | Rust | |
//! | `AKeyEvent_getScanCode` | [`input::KeyEvent.scan_code`](crate::input::KeyEvent#structfield.scan_code) | Rust | |
//! | `AMotionEvent_getAction` | [`input::EventInfo.action`](crate::input::EventInfo#structfield.action) | Rust | |
//! | `AMotionEvent_getActionButton` | [`input::MotionEvent.action_button`](crate::input::MotionEvent#structfield.action_button) | Rust | |
//! | `AMotionEvent_getAxisValue` | [`input::MotionEvent::axis`](crate::input::MotionEvent::axis) | Rust | |
//! | `AMotionEvent_getButtonState` | [`input::MotionEvent.button_state`](crate::input::MotionEvent#structfield.button_state) | Rust | |
//! | `AMotionEvent_getClassification` | [`input::MotionEvent.classification`](crate::input::MotionEvent#structfield.classification) | Rust | |
//! | `AMotionEvent_getDownTime` | [`input::EventInfo.down_time`](crate::input::EventInfo#structfield.down_time) | Rust | |
//! | `AMotionEvent_getEdgeFlags` | [`input::MotionEvent.edge_flags`](crate::input::MotionEvent#structfield.edge_flags) | Rust | |
//! | `AMotionEvent_getEventTime` | [`input::EventInfo.event_time`](crate::input::EventInfo#structfield.event_time) | Rust | |
//! | `AMotionEvent_getFlags` | [`input::EventInfo.flags`](crate::input::EventInfo#structfield.flags) | Rust | |
//! | `AMotionEvent_getHistoricalAxisValue` | [`input::MotionEvent::historical_axis`](crate::input::MotionEvent::historical_axis) | Rust | |
//! | `AMotionEvent_getHistoricalEventTime` | [`input::Sample.event_time`](crate::input::Sample#structfield.event_time) | Rust | |
//! | `AMotionEvent_getHistoricalOrientation` | [`input::MotionEvent::historical_axis`](crate::input::MotionEvent::historical_axis) | Rust | |
//! | `AMotionEvent_getHistoricalPressure` | [`input::MotionEvent::historical_axis`](crate::input::MotionEvent::historical_axis) | Rust | |
//! | `AMotionEvent_getHistoricalRawX` | [`input::Pointer::raw_x`](crate::input::Pointer::raw_x) | Rust | Read the pointer in the selected history sample. |
//! | `AMotionEvent_getHistoricalRawY` | [`input::Pointer::raw_y`](crate::input::Pointer::raw_y) | Rust | Read the pointer in the selected history sample. |
//! | `AMotionEvent_getHistoricalSize` | [`input::MotionEvent::historical_axis`](crate::input::MotionEvent::historical_axis) | Rust | |
//! | `AMotionEvent_getHistoricalToolMajor` | [`input::MotionEvent::historical_axis`](crate::input::MotionEvent::historical_axis) | Rust | |
//! | `AMotionEvent_getHistoricalToolMinor` | [`input::MotionEvent::historical_axis`](crate::input::MotionEvent::historical_axis) | Rust | |
//! | `AMotionEvent_getHistoricalTouchMajor` | [`input::MotionEvent::historical_axis`](crate::input::MotionEvent::historical_axis) | Rust | |
//! | `AMotionEvent_getHistoricalTouchMinor` | [`input::MotionEvent::historical_axis`](crate::input::MotionEvent::historical_axis) | Rust | |
//! | `AMotionEvent_getHistoricalX` | [`input::MotionEvent::historical_axis`](crate::input::MotionEvent::historical_axis) | Rust | |
//! | `AMotionEvent_getHistoricalY` | [`input::MotionEvent::historical_axis`](crate::input::MotionEvent::historical_axis) | Rust | |
//! | `AMotionEvent_getHistorySize` | [`input::MotionEvent::history`](crate::input::MotionEvent::history) | Rust | |
//! | `AMotionEvent_getMetaState` | [`input::EventInfo.meta_state`](crate::input::EventInfo#structfield.meta_state) | Rust | |
//! | `AMotionEvent_getOrientation` | [`input::Pointer::orientation`](crate::input::Pointer::orientation) | Rust | |
//! | `AMotionEvent_getPointerCount` | [`input::MotionEvent::pointers`](crate::input::MotionEvent::pointers) | Rust | |
//! | `AMotionEvent_getPointerId` | [`input::Pointer.id`](crate::input::Pointer#structfield.id) | Rust | |
//! | `AMotionEvent_getPressure` | [`input::Pointer::pressure`](crate::input::Pointer::pressure) | Rust | |
//! | `AMotionEvent_getRawX` | [`input::Pointer::raw_x`](crate::input::Pointer::raw_x) | Rust | |
//! | `AMotionEvent_getRawY` | [`input::Pointer::raw_y`](crate::input::Pointer::raw_y) | Rust | |
//! | `AMotionEvent_getSize` | [`input::Pointer::size`](crate::input::Pointer::size) | Rust | |
//! | `AMotionEvent_getToolMajor` | [`input::Pointer::tool_major`](crate::input::Pointer::tool_major) | Rust | |
//! | `AMotionEvent_getToolMinor` | [`input::Pointer::tool_minor`](crate::input::Pointer::tool_minor) | Rust | |
//! | `AMotionEvent_getToolType` | [`input::Pointer.tool_type`](crate::input::Pointer#structfield.tool_type) | Rust | |
//! | `AMotionEvent_getTouchMajor` | [`input::Pointer::touch_major`](crate::input::Pointer::touch_major) | Rust | |
//! | `AMotionEvent_getTouchMinor` | [`input::Pointer::touch_minor`](crate::input::Pointer::touch_minor) | Rust | |
//! | `AMotionEvent_getX` | [`input::MotionEvent::axis`](crate::input::MotionEvent::axis) | Rust | |
//! | `AMotionEvent_getXOffset` | [`input::MotionEvent.offset`](crate::input::MotionEvent#structfield.offset) | Rust | |
//! | `AMotionEvent_getXPrecision` | [`input::MotionEvent.precision`](crate::input::MotionEvent#structfield.precision) | Rust | |
//! | `AMotionEvent_getY` | [`input::MotionEvent::axis`](crate::input::MotionEvent::axis) | Rust | |
//! | `AMotionEvent_getYOffset` | [`input::MotionEvent.offset`](crate::input::MotionEvent#structfield.offset) | Rust | |
//! | `AMotionEvent_getYPrecision` | [`input::MotionEvent.precision`](crate::input::MotionEvent#structfield.precision) | Rust | |
//! | `ANativeActivity_finish` | [`activity::NativeActivity::finish`](crate::activity::NativeActivity::finish) | Local | |
//! | `ANativeActivity_hideSoftInput` | [`activity::NativeActivity::hide_soft_input`](crate::activity::NativeActivity::hide_soft_input) | Local | |
//! | `ANativeActivity_setWindowFlags` | [`activity::NativeActivity::set_window_flags`](crate::activity::NativeActivity::set_window_flags) | Local | |
//! | `ANativeActivity_setWindowFormat` | [`activity::NativeActivity.window_format`](crate::activity::NativeActivity#structfield.window_format) | Local | |
//! | `ANativeActivity_showSoftInput` | [`activity::NativeActivity::show_soft_input`](crate::activity::NativeActivity::show_soft_input) | Local | |
//!
//! ## Logging
//!
//! Supply format_args! or a Display value. Each Log owns its hooks and priority threshold. The default aborter terminates the process.
//!
//! | Android name | Rust API | Boundary | Notes |
//! |---|---|---|---|
//! | `__android_log_assert` | [`log::Log::assertion_failed`](crate::log::Log::assertion_failed) | Rust | |
//! | `__android_log_buf_print` | [`log::Log::buf_write`](crate::log::Log::buf_write) | Rust | |
//! | `__android_log_buf_write` | [`log::Log::buf_write`](crate::log::Log::buf_write) | Rust | |
//! | `__android_log_call_aborter` | [`log::Log::call_aborter`](crate::log::Log::call_aborter) | Rust | |
//! | `__android_log_default_aborter` | [`log::default_aborter`](crate::log::default_aborter) | Rust | |
//! | `__android_log_get_minimum_priority` | [`log::Log::minimum`](crate::log::Log::minimum) | Rust | |
//! | `__android_log_is_loggable` | [`log::Log::is_loggable`](crate::log::Log::is_loggable) | Rust | |
//! | `__android_log_is_loggable_len` | [`log::Log::is_loggable`](crate::log::Log::is_loggable) | Rust | |
//! | `__android_log_logd_logger` | [`log::logd_logger`](crate::log::logd_logger) | Rust | |
//! | `__android_log_print` | [`log::Log::write`](crate::log::Log::write) | Rust | |
//! | `__android_log_set_aborter` | [`log::Log::set_aborter`](crate::log::Log::set_aborter) | Rust | |
//! | `__android_log_set_default_tag` | [`log::Log::set_default_tag`](crate::log::Log::set_default_tag) | Rust | |
//! | `__android_log_set_logger` | [`log::Log::set_logger`](crate::log::Log::set_logger) | Rust | |
//! | `__android_log_set_minimum_priority` | [`log::Log::set_minimum`](crate::log::Log::set_minimum) | Rust | |
//! | `__android_log_stderr_logger` | [`log::stderr_logger`](crate::log::stderr_logger) | Rust | |
//! | `__android_log_vprint` | [`log::Log::write`](crate::log::Log::write) | Rust | |
//! | `__android_log_write` | [`log::Log::write`](crate::log::Log::write) | Rust | |
//! | `__android_log_write_log_message` | [`log::Log::write_message`](crate::log::Log::write_message) | Rust | |
//!
//! ## System services
//!
//! Work hints do not change host scheduling. Thermal state is supplied by the Rust host. Mounts are directory-backed registrations. OBB footer inspection reads the original binary metadata.
//!
//! | Android name | Rust API | Boundary | Notes |
//! |---|---|---|---|
//! | `AObbInfo_delete` | [`std::mem::drop`] | Ownership | |
//! | `AObbInfo_getFlags` | [`system::ObbInfo.flags`](crate::system::ObbInfo#structfield.flags) | Rust | |
//! | `AObbInfo_getPackageName` | [`system::ObbInfo.package_name`](crate::system::ObbInfo#structfield.package_name) | Rust | |
//! | `AObbInfo_getVersion` | [`system::ObbInfo.version`](crate::system::ObbInfo#structfield.version) | Rust | |
//! | `AObbScanner_getObbInfo` | [`system::ObbInfo::scan`](crate::system::ObbInfo::scan) | Rust | |
//! | `APerformanceHint_closeSession` | [`std::mem::drop`] | Ownership | |
//! | `APerformanceHint_createSession` | [`system::HintSession::new`](crate::system::HintSession::new) | Local | |
//! | `APerformanceHint_createSessionUsingConfig` | [`system::SessionConfig::create_session`](crate::system::SessionConfig::create_session) | Local | |
//! | `APerformanceHint_getManager` | [`system::HintSession`](crate::system::HintSession) | Local | Session constructors replace the singleton. |
//! | `APerformanceHint_getPreferredUpdateRateNanos` | [`system::HintSession::PREFERRED_RATE_NS`](crate::system::HintSession::PREFERRED_RATE_NS) | Local | |
//! | `APerformanceHint_notifyWorkloadReset` | [`system::HintSession::reset`](crate::system::HintSession::reset) | Local | |
//! | `APerformanceHint_reportActualWorkDuration` | [`system::HintSession::report_actual`](crate::system::HintSession::report_actual) | Local | |
//! | `APerformanceHint_reportActualWorkDuration2` | [`system::HintSession::report`](crate::system::HintSession::report) | Local | |
//! | `APerformanceHint_setPreferPowerEfficiency` | [`system::HintSession::prefer_power_efficiency`](crate::system::HintSession::prefer_power_efficiency) | Local | |
//! | `APerformanceHint_setThreads` | [`system::HintSession::set_threads`](crate::system::HintSession::set_threads) | Local | |
//! | `APerformanceHint_updateTargetWorkDuration` | [`system::HintSession::set_target`](crate::system::HintSession::set_target) | Local | |
//! | `ASessionCreationConfig_create` | [`system::SessionConfig`](crate::system::SessionConfig) | Rust | |
//! | `ASessionCreationConfig_release` | [`std::mem::drop`] | Ownership | |
//! | `ASessionCreationConfig_setPreferPowerEfficiency` | [`system::SessionConfig.prefer_power_efficiency`](crate::system::SessionConfig#structfield.prefer_power_efficiency) | Rust | |
//! | `ASessionCreationConfig_setTargetWorkDurationNanos` | [`system::SessionConfig::set_target`](crate::system::SessionConfig::set_target) | Rust | |
//! | `ASessionCreationConfig_setTids` | [`system::SessionConfig::set_threads`](crate::system::SessionConfig::set_threads) | Rust | |
//! | `AStorageManager_delete` | [`std::mem::drop`] | Ownership | |
//! | `AStorageManager_getMountedObbPath` | [`system::StorageManager::mounted_path`](crate::system::StorageManager::mounted_path) | Local | |
//! | `AStorageManager_isObbMounted` | [`system::StorageManager::is_mounted`](crate::system::StorageManager::is_mounted) | Local | |
//! | `AStorageManager_mountObb` | [`system::StorageManager::mount`](crate::system::StorageManager::mount) | Local | |
//! | `AStorageManager_new` | [`system::StorageManager`](crate::system::StorageManager) | Local | |
//! | `AStorageManager_unmountObb` | [`system::StorageManager::unmount`](crate::system::StorageManager::unmount) | Local | |
//! | `AThermal_acquireManager` | [`system::ThermalManager`](crate::system::ThermalManager) | Local | |
//! | `AThermal_getCurrentThermalStatus` | [`system::ThermalManager::status`](crate::system::ThermalManager::status) | Local | |
//! | `AThermal_getThermalHeadroom` | [`system::ThermalManager::headroom`](crate::system::ThermalManager::headroom) | Local | |
//! | `AThermal_getThermalHeadroomThresholds` | [`system::ThermalManager::THRESHOLDS`](crate::system::ThermalManager::THRESHOLDS) | Local | |
//! | `AThermal_registerThermalStatusListener` | [`system::ThermalManager::register`](crate::system::ThermalManager::register) | Local | |
//! | `AThermal_releaseManager` | [`std::mem::drop`] | Ownership | |
//! | `AThermal_unregisterThermalStatusListener` | [`system::ThermalManager::unregister`](crate::system::ThermalManager::unregister) | Local | |
//! | `AWorkDuration_create` | [`system::WorkDuration`](crate::system::WorkDuration) | Rust | |
//! | `AWorkDuration_release` | [`std::mem::drop`] | Ownership | |
//! | `AWorkDuration_setActualCpuDurationNanos` | [`system::WorkDuration.cpu_ns`](crate::system::WorkDuration#structfield.cpu_ns) | Rust | |
//! | `AWorkDuration_setActualGpuDurationNanos` | [`system::WorkDuration.gpu_ns`](crate::system::WorkDuration#structfield.gpu_ns) | Rust | |
//! | `AWorkDuration_setActualTotalDurationNanos` | [`system::WorkDuration.total_ns`](crate::system::WorkDuration#structfield.total_ns) | Rust | |
//! | `AWorkDuration_setWorkPeriodStartTimestampNanos` | [`system::WorkDuration.start_timestamp_ns`](crate::system::WorkDuration#structfield.start_timestamp_ns) | Rust | |
//!
//! ## Windows, shared buffers and fences
//!
//! A software window owns front and back frames. Buffer locks are Rust borrows. Shared handles use Rust channels. Software fences provide in-process synchronization without native descriptors.
//!
//! | Android name | Rust API | Boundary | Notes |
//! |---|---|---|---|
//! | `AHardwareBuffer_acquire` | [`std::clone::Clone::clone`] | Ownership | |
//! | `AHardwareBuffer_allocate` | [`window::buffer::HardwareBuffer::allocate`](crate::window::buffer::HardwareBuffer::allocate) | CPU | |
//! | `AHardwareBuffer_describe` | [`window::buffer::HardwareBuffer::describe`](crate::window::buffer::HardwareBuffer::describe) | CPU | |
//! | `AHardwareBuffer_isSupported` | [`window::buffer::Descriptor::is_supported`](crate::window::buffer::Descriptor::is_supported) | CPU | |
//! | `AHardwareBuffer_lock` | [`window::buffer::HardwareBuffer::write`](crate::window::buffer::HardwareBuffer::write) | CPU | Use read for a read-only lease. |
//! | `AHardwareBuffer_recvHandleFromUnixSocket` | [`window::buffer::HardwareBuffer::receive_handle`](crate::window::buffer::HardwareBuffer::receive_handle) | Local | Rust channel. |
//! | `AHardwareBuffer_release` | [`std::mem::drop`] | Ownership | |
//! | `AHardwareBuffer_sendHandleToUnixSocket` | [`window::buffer::HardwareBuffer::send_handle`](crate::window::buffer::HardwareBuffer::send_handle) | Local | Rust channel. |
//! | `AHardwareBuffer_unlock` | [`std::mem::drop`] | Ownership | |
//! | `ANativeWindow_acquire` | [`std::clone::Clone::clone`] | Ownership | |
//! | `ANativeWindow_fromSurface` | [`window::NativeWindow`](crate::window::NativeWindow) | No JNI | Share the typed window itself. |
//! | `ANativeWindow_getFormat` | [`window::NativeWindow::format`](crate::window::NativeWindow::format) | CPU | |
//! | `ANativeWindow_getHeight` | [`window::NativeWindow::dimensions`](crate::window::NativeWindow::dimensions) | CPU | |
//! | `ANativeWindow_getWidth` | [`window::NativeWindow::dimensions`](crate::window::NativeWindow::dimensions) | CPU | |
//! | `ANativeWindow_lock` | [`window::NativeWindow::lock`](crate::window::NativeWindow::lock) | CPU | |
//! | `ANativeWindow_release` | [`std::mem::drop`] | Ownership | |
//! | `ANativeWindow_setBuffersGeometry` | [`window::NativeWindow::set_buffers_geometry`](crate::window::NativeWindow::set_buffers_geometry) | CPU | |
//! | `ANativeWindow_toSurface` | [`window::NativeWindow`](crate::window::NativeWindow) | No JNI | Share the typed window itself. |
//! | `ANativeWindow_unlockAndPost` | [`window::WindowLock::unlock_and_post`](crate::window::WindowLock::unlock_and_post) | CPU | |
//! | `sync_file_info` | [`window::fence::Fence::info`](crate::window::fence::Fence::info) | Local | |
//! | `sync_file_info_free` | [`std::mem::drop`] | Ownership | |
//! | `sync_merge` | [`window::fence::Fence::merge`](crate::window::fence::Fence::merge) | Local | |
//! | `sync_wait` | [`window::fence::Fence::wait`](crate::window::fence::Fence::wait) | Local | |
//!
//! ## Bitmaps and decoding
//!
//! The supported compressed formats are PNG, JPEG and WebP. Assets and files implement Read. Pixel and bitmap locks release at the end of the Rust borrow.
//!
//! | Android name | Rust API | Boundary | Notes |
//! |---|---|---|---|
//! | `AImageDecoderFrameInfo_create` | [`window::decoder::Decoder::frame_info`](crate::window::decoder::Decoder::frame_info) | Rust | |
//! | `AImageDecoderFrameInfo_delete` | [`std::mem::drop`] | Ownership | |
//! | `AImageDecoderFrameInfo_getBlendOp` | [`window::decoder::FrameInfo.blend_op`](crate::window::decoder::FrameInfo#structfield.blend_op) | Rust | |
//! | `AImageDecoderFrameInfo_getDisposeOp` | [`window::decoder::FrameInfo.dispose_op`](crate::window::decoder::FrameInfo#structfield.dispose_op) | Rust | |
//! | `AImageDecoderFrameInfo_getDuration` | [`window::decoder::FrameInfo.duration_ns`](crate::window::decoder::FrameInfo#structfield.duration_ns) | Rust | |
//! | `AImageDecoderFrameInfo_getFrameRect` | [`window::decoder::FrameInfo.rect`](crate::window::decoder::FrameInfo#structfield.rect) | Rust | |
//! | `AImageDecoderFrameInfo_hasAlphaWithinBounds` | [`window::decoder::FrameInfo.has_alpha`](crate::window::decoder::FrameInfo#structfield.has_alpha) | Rust | |
//! | `AImageDecoderHeaderInfo_getAlphaFlags` | [`window::decoder::Header.has_alpha`](crate::window::decoder::Header#structfield.has_alpha) | Rust | |
//! | `AImageDecoderHeaderInfo_getAndroidBitmapFormat` | [`window::decoder::Header.format`](crate::window::decoder::Header#structfield.format) | Rust | |
//! | `AImageDecoderHeaderInfo_getDataSpace` | [`window::decoder::Header.data_space`](crate::window::decoder::Header#structfield.data_space) | Rust | |
//! | `AImageDecoderHeaderInfo_getHeight` | [`window::decoder::Header.height`](crate::window::decoder::Header#structfield.height) | Rust | |
//! | `AImageDecoderHeaderInfo_getMimeType` | [`window::decoder::Header.mime_type`](crate::window::decoder::Header#structfield.mime_type) | Rust | |
//! | `AImageDecoderHeaderInfo_getWidth` | [`window::decoder::Header.width`](crate::window::decoder::Header#structfield.width) | Rust | |
//! | `AImageDecoder_advanceFrame` | [`window::decoder::Decoder::advance_frame`](crate::window::decoder::Decoder::advance_frame) | CPU | |
//! | `AImageDecoder_computeSampledSize` | [`window::decoder::Decoder::sampled_size`](crate::window::decoder::Decoder::sampled_size) | CPU | |
//! | `AImageDecoder_createFromAAsset` | [`window::decoder::Decoder::from_reader`](crate::window::decoder::Decoder::from_reader) | CPU | |
//! | `AImageDecoder_createFromBuffer` | [`window::decoder::Decoder::from_buffer`](crate::window::decoder::Decoder::from_buffer) | CPU | |
//! | `AImageDecoder_createFromFd` | [`window::decoder::Decoder::from_reader`](crate::window::decoder::Decoder::from_reader) | CPU | |
//! | `AImageDecoder_decodeImage` | [`window::decoder::Decoder::decode_into`](crate::window::decoder::Decoder::decode_into) | CPU | |
//! | `AImageDecoder_delete` | [`std::mem::drop`] | Ownership | |
//! | `AImageDecoder_getFrameInfo` | [`window::decoder::Decoder::frame_info`](crate::window::decoder::Decoder::frame_info) | CPU | |
//! | `AImageDecoder_getHeaderInfo` | [`window::decoder::Decoder::header`](crate::window::decoder::Decoder::header) | CPU | |
//! | `AImageDecoder_getMinimumStride` | [`window::decoder::Decoder::minimum_stride`](crate::window::decoder::Decoder::minimum_stride) | CPU | |
//! | `AImageDecoder_getRepeatCount` | [`window::decoder::Decoder::repeat_count`](crate::window::decoder::Decoder::repeat_count) | CPU | |
//! | `AImageDecoder_isAnimated` | [`window::decoder::Decoder::is_animated`](crate::window::decoder::Decoder::is_animated) | CPU | |
//! | `AImageDecoder_resultToString` | [`window::decoder::result_to_string`](crate::window::decoder::result_to_string) | CPU | |
//! | `AImageDecoder_rewind` | [`window::decoder::Decoder::rewind`](crate::window::decoder::Decoder::rewind) | CPU | |
//! | `AImageDecoder_setAndroidBitmapFormat` | [`window::decoder::Decoder::set_format`](crate::window::decoder::Decoder::set_format) | CPU | |
//! | `AImageDecoder_setCrop` | [`window::decoder::Decoder::set_crop`](crate::window::decoder::Decoder::set_crop) | CPU | |
//! | `AImageDecoder_setDataSpace` | [`window::decoder::Decoder::set_data_space`](crate::window::decoder::Decoder::set_data_space) | CPU | |
//! | `AImageDecoder_setInternallyHandleDisposePrevious` | [`window::decoder::Decoder::set_internally_handle_dispose_previous`](crate::window::decoder::Decoder::set_internally_handle_dispose_previous) | CPU | |
//! | `AImageDecoder_setTargetSize` | [`window::decoder::Decoder::set_target_size`](crate::window::decoder::Decoder::set_target_size) | CPU | |
//! | `AImageDecoder_setUnpremultipliedRequired` | [`window::decoder::Decoder::set_unpremultiplied`](crate::window::decoder::Decoder::set_unpremultiplied) | CPU | |
//! | `AndroidBitmap_compress` | [`window::bitmap::Bitmap::compress`](crate::window::bitmap::Bitmap::compress) | CPU | |
//! | `AndroidBitmap_getDataSpace` | [`window::bitmap::BitmapInfo.data_space`](crate::window::bitmap::BitmapInfo#structfield.data_space) | CPU | |
//! | `AndroidBitmap_getHardwareBuffer` | [`window::bitmap::Bitmap::hardware_buffer`](crate::window::bitmap::Bitmap::hardware_buffer) | CPU | |
//! | `AndroidBitmap_getInfo` | [`window::bitmap::Bitmap::info`](crate::window::bitmap::Bitmap::info) | CPU | |
//! | `AndroidBitmap_lockPixels` | [`window::bitmap::Bitmap::pixels_mut`](crate::window::bitmap::Bitmap::pixels_mut) | CPU | |
//! | `AndroidBitmap_unlockPixels` | [`window::bitmap::Bitmap::pixels_mut`](crate::window::bitmap::Bitmap::pixels_mut) | Ownership | End the mutable borrow. |
//!
//! ## Image readers
//!
//! The reader is a bounded queue. Dropping an Image releases its slot. Asynchronous operations use software fences.
//!
//! | Android name | Rust API | Boundary | Notes |
//! |---|---|---|---|
//! | `AImageReader_acquireLatestImage` | [`window::reader::ImageReader::acquire_latest`](crate::window::reader::ImageReader::acquire_latest) | CPU | |
//! | `AImageReader_acquireLatestImageAsync` | [`window::reader::ImageReader::acquire_async`](crate::window::reader::ImageReader::acquire_async) | CPU | |
//! | `AImageReader_acquireNextImage` | [`window::reader::ImageReader::acquire_next`](crate::window::reader::ImageReader::acquire_next) | CPU | |
//! | `AImageReader_acquireNextImageAsync` | [`window::reader::ImageReader::acquire_async`](crate::window::reader::ImageReader::acquire_async) | CPU | |
//! | `AImageReader_delete` | [`std::mem::drop`] | Ownership | |
//! | `AImageReader_getFormat` | [`window::reader::ImageReader::format`](crate::window::reader::ImageReader::format) | CPU | |
//! | `AImageReader_getHeight` | [`window::reader::ImageReader::height`](crate::window::reader::ImageReader::height) | CPU | |
//! | `AImageReader_getMaxImages` | [`window::reader::ImageReader::max_images`](crate::window::reader::ImageReader::max_images) | CPU | |
//! | `AImageReader_getWidth` | [`window::reader::ImageReader::width`](crate::window::reader::ImageReader::width) | CPU | |
//! | `AImageReader_getWindow` | [`window::reader::ImageReader::window`](crate::window::reader::ImageReader::window) | CPU | |
//! | `AImageReader_new` | [`window::reader::ImageReader::new`](crate::window::reader::ImageReader::new) | CPU | |
//! | `AImageReader_newWithUsage` | [`window::reader::ImageReader::with_usage`](crate::window::reader::ImageReader::with_usage) | CPU | |
//! | `AImageReader_setImageListener` | [`window::reader::ImageReader::set_listener`](crate::window::reader::ImageReader::set_listener) | CPU | |
//! | `AImage_delete` | [`std::mem::drop`] | Ownership | |
//! | `AImage_deleteAsync` | [`window::reader::Image::release_async`](crate::window::reader::Image::release_async) | CPU | |
//! | `AImage_getCropRect` | [`window::reader::Image::crop_rect`](crate::window::reader::Image::crop_rect) | CPU | |
//! | `AImage_getFormat` | [`window::reader::Image::format`](crate::window::reader::Image::format) | CPU | |
//! | `AImage_getHardwareBuffer` | [`window::reader::Image::hardware_buffer`](crate::window::reader::Image::hardware_buffer) | CPU | |
//! | `AImage_getHeight` | [`window::reader::Image::height`](crate::window::reader::Image::height) | CPU | |
//! | `AImage_getNumberOfPlanes` | [`window::reader::Image::plane_count`](crate::window::reader::Image::plane_count) | CPU | |
//! | `AImage_getPlaneData` | [`window::reader::Plane.data`](crate::window::reader::Plane#structfield.data) | CPU | |
//! | `AImage_getPlanePixelStride` | [`window::reader::Plane.pixel_stride`](crate::window::reader::Plane#structfield.pixel_stride) | CPU | |
//! | `AImage_getPlaneRowStride` | [`window::reader::Plane.row_stride`](crate::window::reader::Plane#structfield.row_stride) | CPU | |
//! | `AImage_getTimestamp` | [`window::reader::Image::timestamp`](crate::window::reader::Image::timestamp) | CPU | |
//! | `AImage_getWidth` | [`window::reader::Image::width`](crate::window::reader::Image::width) | CPU | |
//!
//! ## Surface controls and textures
//!
//! Call Transaction::edit on the target and modify its Update. Apply publishes the state atomically. Use [Layer::from_state](crate::window::compositor::Layer::from_state) for CPU composition in parent coordinates. The host owns global stacking and presentation.
//! After attaching a texture, call [Gl::bind_surface_texture](crate::window::gles::Gl::bind_surface_texture) to upload and sample the latest frame.
//!
//! | Android name | Rust API | Boundary | Notes |
//! |---|---|---|---|
//! | `ASurfaceControl_acquire` | [`std::clone::Clone::clone`] | Ownership | |
//! | `ASurfaceControl_create` | [`window::surface::SurfaceControl::new`](crate::window::surface::SurfaceControl::new) | Local | |
//! | `ASurfaceControl_createFromWindow` | [`window::surface::SurfaceControl::from_window`](crate::window::surface::SurfaceControl::from_window) | Local | |
//! | `ASurfaceControl_fromJava` | [`window::surface::SurfaceControl::from_window`](crate::window::surface::SurfaceControl::from_window) | No JNI | Supply a Rust window. |
//! | `ASurfaceControl_release` | [`std::mem::drop`] | Ownership | |
//! | `ASurfaceTexture_acquireANativeWindow` | [`window::surface::SurfaceTexture::window`](crate::window::surface::SurfaceTexture::window) | CPU | |
//! | `ASurfaceTexture_attachToGLContext` | [`window::surface::SurfaceTexture::attach`](crate::window::surface::SurfaceTexture::attach) | Local | Attach a local texture name. |
//! | `ASurfaceTexture_detachFromGLContext` | [`window::surface::SurfaceTexture::detach`](crate::window::surface::SurfaceTexture::detach) | CPU | |
//! | `ASurfaceTexture_fromSurfaceTexture` | [`window::surface::SurfaceTexture::new`](crate::window::surface::SurfaceTexture::new) | No JNI | Supply a Rust window. |
//! | `ASurfaceTexture_getTimestamp` | [`window::surface::SurfaceTexture::timestamp`](crate::window::surface::SurfaceTexture::timestamp) | CPU | |
//! | `ASurfaceTexture_getTransformMatrix` | [`window::surface::SurfaceTexture::transform_matrix`](crate::window::surface::SurfaceTexture::transform_matrix) | CPU | |
//! | `ASurfaceTexture_release` | [`std::mem::drop`] | Ownership | |
//! | `ASurfaceTexture_updateTexImage` | [`window::surface::SurfaceTexture::update_tex_image`](crate::window::surface::SurfaceTexture::update_tex_image) | CPU | Use Gl::bind_surface_texture for a GLES sampler. |
//! | `ASurfaceTransactionStats_getASurfaceControls` | [`window::surface::Stats::controls`](crate::window::surface::Stats::controls) | Local | |
//! | `ASurfaceTransactionStats_getAcquireTime` | [`window::surface::Stats::acquire_time`](crate::window::surface::Stats::acquire_time) | Local | |
//! | `ASurfaceTransactionStats_getLatchTime` | [`window::surface::Stats.latch_time`](crate::window::surface::Stats#structfield.latch_time) | Local | |
//! | `ASurfaceTransactionStats_getPreviousReleaseFenceFd` | [`window::surface::Stats::previous_release_fence`](crate::window::surface::Stats::previous_release_fence) | Local | Software fence. |
//! | `ASurfaceTransactionStats_releaseASurfaceControls` | [`std::mem::drop`] | Ownership | |
//! | `ASurfaceTransaction_apply` | [`window::surface::Transaction::apply`](crate::window::surface::Transaction::apply) | Local | |
//! | `ASurfaceTransaction_clearFrameRate` | [`window::surface::Update::clear_frame_rate`](crate::window::surface::Update::clear_frame_rate) | Local | |
//! | `ASurfaceTransaction_create` | [`window::surface::Transaction`](crate::window::surface::Transaction) | Local | |
//! | `ASurfaceTransaction_delete` | [`std::mem::drop`] | Ownership | |
//! | `ASurfaceTransaction_reparent` | [`window::surface::Update::reparent`](crate::window::surface::Update::reparent) | Local | |
//! | `ASurfaceTransaction_setBuffer` | [`window::surface::Update::set_buffer`](crate::window::surface::Update::set_buffer) | Local | |
//! | `ASurfaceTransaction_setBufferAlpha` | [`window::surface::Update.alpha`](crate::window::surface::Update#structfield.alpha) | Local | |
//! | `ASurfaceTransaction_setBufferDataSpace` | [`window::surface::Update.data_space`](crate::window::surface::Update#structfield.data_space) | Local | |
//! | `ASurfaceTransaction_setBufferTransform` | [`window::surface::Update.transform`](crate::window::surface::Update#structfield.transform) | Local | |
//! | `ASurfaceTransaction_setBufferTransparency` | [`window::surface::Update.transparency`](crate::window::surface::Update#structfield.transparency) | Local | |
//! | `ASurfaceTransaction_setColor` | [`window::surface::Update.color`](crate::window::surface::Update#structfield.color) | Local | |
//! | `ASurfaceTransaction_setCrop` | [`window::surface::Update.crop`](crate::window::surface::Update#structfield.crop) | Local | |
//! | `ASurfaceTransaction_setDamageRegion` | [`window::surface::Update.damage`](crate::window::surface::Update#structfield.damage) | Local | |
//! | `ASurfaceTransaction_setDesiredPresentTime` | [`window::surface::Transaction.desired_present_time`](crate::window::surface::Transaction#structfield.desired_present_time) | Local | |
//! | `ASurfaceTransaction_setEnableBackPressure` | [`window::surface::Update.back_pressure`](crate::window::surface::Update#structfield.back_pressure) | Local | |
//! | `ASurfaceTransaction_setFrameRate` | [`window::surface::Update::set_frame_rate`](crate::window::surface::Update::set_frame_rate) | Local | |
//! | `ASurfaceTransaction_setFrameRateWithChangeStrategy` | [`window::surface::Update::set_frame_rate`](crate::window::surface::Update::set_frame_rate) | Local | |
//! | `ASurfaceTransaction_setGeometry` | [`window::surface::Update.geometry`](crate::window::surface::Update#structfield.geometry) | Local | |
//! | `ASurfaceTransaction_setOnCommit` | [`window::surface::Transaction::on_commit`](crate::window::surface::Transaction::on_commit) | Local | |
//! | `ASurfaceTransaction_setOnComplete` | [`window::surface::Transaction::on_complete`](crate::window::surface::Transaction::on_complete) | Local | |
//! | `ASurfaceTransaction_setPosition` | [`window::surface::Update.position`](crate::window::surface::Update#structfield.position) | Local | |
//! | `ASurfaceTransaction_setScale` | [`window::surface::Update.scale`](crate::window::surface::Update#structfield.scale) | Local | |
//! | `ASurfaceTransaction_setVisibility` | [`window::surface::Update.visible`](crate::window::surface::Update#structfield.visible) | Local | |
//! | `ASurfaceTransaction_setZOrder` | [`window::surface::Update.z_order`](crate::window::surface::Update#structfield.z_order) | Local | |
//!
//! ## EGL window adapter
//!
//! Use a software display and a scoped current context. Window swaps publish complete frames and preserve window identity across resizes. Pbuffers and images use CPU storage. No native handles, drivers or vertical synchronization are provided.
//!
//! | Android name | Rust API | Boundary | Notes |
//! |---|---|---|---|
//! | `eglBindAPI` | [`window::egl::bind_api`](crate::window::egl::bind_api) | CPU | |
//! | `eglBindTexImage` | [`window::egl::Surface::bind_tex_image`](crate::window::egl::Surface::bind_tex_image) | CPU | |
//! | `eglChooseConfig` | [`window::egl::Display::choose_config`](crate::window::egl::Display::choose_config) | CPU | |
//! | `eglClientWaitSyncKHR` | [`window::fence::Fence::wait`](crate::window::fence::Fence::wait) | CPU | |
//! | `eglCopyBuffers` | [`window::egl::Surface::copy_buffers`](crate::window::egl::Surface::copy_buffers) | CPU | |
//! | `eglCreateContext` | [`window::egl::Display::create_context`](crate::window::egl::Display::create_context) | CPU | |
//! | `eglCreateImageKHR` | [`window::egl::Display::create_image`](crate::window::egl::Display::create_image) | CPU | |
//! | `eglCreatePbufferFromClientBuffer` | [`window::egl::Display::pbuffer_from_client_buffer`](crate::window::egl::Display::pbuffer_from_client_buffer) | CPU | |
//! | `eglCreatePbufferSurface` | [`window::egl::Display::create_pbuffer`](crate::window::egl::Display::create_pbuffer) | CPU | |
//! | `eglCreatePixmapSurface` | [`window::egl::Display::create_pixmap`](crate::window::egl::Display::create_pixmap) | CPU | |
//! | `eglCreateSyncKHR` | [`window::egl::Current::completion_fence`](crate::window::egl::Current::completion_fence) | CPU | All submitted CPU work is synchronous. |
//! | `eglCreateWindowSurface` | [`window::egl::Display::create_window_surface`](crate::window::egl::Display::create_window_surface) | CPU | |
//! | `eglDestroyContext` | [`std::mem::drop`] | Ownership | |
//! | `eglDestroyImageKHR` | [`std::mem::drop`] | Ownership | |
//! | `eglDestroySurface` | [`std::mem::drop`] | Ownership | |
//! | `eglDestroySyncKHR` | [`std::mem::drop`] | Ownership | |
//! | `eglDupNativeFenceFDANDROID` | [`window::fence::Fence`](crate::window::fence::Fence) | Limited | Clone a software fence. Native file descriptors are unavailable. |
//! | `eglGetConfigAttrib` | [`window::egl::Config`](crate::window::egl::Config) | CPU | |
//! | `eglGetConfigs` | [`window::egl::Display::configs`](crate::window::egl::Display::configs) | CPU | |
//! | `eglGetCurrentContext` | [`window::egl::Context::current`](crate::window::egl::Context::current) | CPU | |
//! | `eglGetCurrentDisplay` | [`window::egl::Display::current`](crate::window::egl::Display::current) | CPU | |
//! | `eglGetCurrentSurface` | [`window::egl::Surface::current_draw`](crate::window::egl::Surface::current_draw) | CPU | Also use Surface::current_read. |
//! | `eglGetDisplay` | [`window::egl::Display::software`](crate::window::egl::Display::software) | CPU | |
//! | `eglGetError` | [`window::egl::take_error`](crate::window::egl::take_error) | CPU | |
//! | `eglGetNativeClientBufferANDROID` | [`window::buffer::HardwareBuffer`](crate::window::buffer::HardwareBuffer) | CPU | Use a Rust hardware buffer directly. |
//! | `eglGetProcAddress` | [`window::egl::Command::lookup`](crate::window::egl::Command::lookup) | CPU | Typed command lookup. Native handles are unavailable. |
//! | `eglInitialize` | [`window::egl::Display::initialize`](crate::window::egl::Display::initialize) | CPU | |
//! | `eglMakeCurrent` | [`window::egl::Context::make_current`](crate::window::egl::Context::make_current) | CPU | |
//! | `eglQueryAPI` | [`window::egl::query_api`](crate::window::egl::query_api) | CPU | OpenGL ES software subset. |
//! | `eglQueryContext` | [`window::egl::Context::client`](crate::window::egl::Context::client) | CPU | |
//! | `eglQueryString` | [`window::egl::Display::query`](crate::window::egl::Display::query) | CPU | |
//! | `eglQuerySurface` | [`window::egl::Surface::query`](crate::window::egl::Surface::query) | CPU | |
//! | `eglReleaseTexImage` | [`std::mem::drop`] | Ownership | Drop the TextureImage lease. |
//! | `eglReleaseThread` | [`window::egl::Current::release`](crate::window::egl::Current::release) | CPU | |
//! | `eglSetDamageRegionKHR` | [`window::egl::Current::set_damage_region`](crate::window::egl::Current::set_damage_region) | CPU | |
//! | `eglSurfaceAttrib` | [`window::egl::Surface::set_attribute`](crate::window::egl::Surface::set_attribute) | CPU | |
//! | `eglSwapBuffers` | [`window::egl::Current::swap_buffers`](crate::window::egl::Current::swap_buffers) | CPU | |
//! | `eglSwapBuffersWithDamageEXT` | [`window::egl::Current::swap_with_damage`](crate::window::egl::Current::swap_with_damage) | CPU | |
//! | `eglSwapBuffersWithDamageKHR` | [`window::egl::Current::swap_with_damage`](crate::window::egl::Current::swap_with_damage) | CPU | |
//! | `eglSwapInterval` | [`window::egl::Current::set_swap_interval`](crate::window::egl::Current::set_swap_interval) | Limited | Scheduling hint only. |
//! | `eglTerminate` | [`window::egl::Display::terminate`](crate::window::egl::Display::terminate) | CPU | |
//! | `eglWaitClient` | [`window::egl::Current::wait_client`](crate::window::egl::Current::wait_client) | CPU | |
//! | `eglWaitGL` | [`window::egl::Current::wait_client`](crate::window::egl::Current::wait_client) | CPU | |
//! | `eglWaitNative` | [`window::egl::Current::wait_client`](crate::window::egl::Current::wait_client) | Limited | Only synchronous CPU work is available. |
//! | `eglWaitSyncKHR` | [`window::fence::Fence::wait`](crate::window::fence::Fence::wait) | CPU | Software fence wait on the calling thread. |
//!
//! ## GLES software operations
//!
//! These Rust operations correspond to the functions called by the Shiraz GL10 and GLES bridges. They implement RGBA8 surfaces, fixed-function transforms, textured and shaded primitives, and a bounded subset of straight-line GLSL ES. Unsupported shader syntax fails at compile time. Enable tests by setting the corresponding optional state. All operations report errors directly.
//!
//! | Android name | Rust API | Boundary | Notes |
//! |---|---|---|---|
//! | `glActiveTexture` | [`window::gles::Gl::bind_texture`](crate::window::gles::Gl::bind_texture) | CPU | Pass the unit to bind_texture. |
//! | `glAttachShader` | [`window::gles::Program::link`](crate::window::gles::Program::link) | Limited | Pass compiled stages to the linker. |
//! | `glBindAttribLocation` | [`window::gles::Program::link`](crate::window::gles::Program::link) | CPU | Pass name and location bindings at link time. |
//! | `glBindBuffer` | [`window::gles::VertexArray::set_attribute`](crate::window::gles::VertexArray::set_attribute) | CPU | Select the buffer as part of the attribute. |
//! | `glBindFramebuffer` | [`window::gles::Gl::bind_framebuffer`](crate::window::gles::Gl::bind_framebuffer) | CPU | |
//! | `glBindRenderbuffer` | [`window::gles::Framebuffer::attach`](crate::window::gles::Framebuffer::attach) | CPU | Attach the typed renderbuffer directly. |
//! | `glBindTexture` | [`window::gles::Gl::bind_texture`](crate::window::gles::Gl::bind_texture) | CPU | |
//! | `glBindVertexArray` | [`window::gles::Gl.vertices`](crate::window::gles::Gl#structfield.vertices) | CPU | |
//! | `glBlendColor` | [`window::gles::State.blend_color`](crate::window::gles::State#structfield.blend_color) | CPU | |
//! | `glBlendEquation` | [`window::gles::Blend.equation`](crate::window::gles::Blend#structfield.equation) | CPU | |
//! | `glBlendEquationSeparate` | [`window::gles::State.blend`](crate::window::gles::State#structfield.blend) | CPU | |
//! | `glBlendFunc` | [`window::gles::Blend`](crate::window::gles::Blend) | CPU | |
//! | `glBlendFuncSeparate` | [`window::gles::State.blend`](crate::window::gles::State#structfield.blend) | CPU | |
//! | `glBufferData` | [`window::gles::Buffer::upload`](crate::window::gles::Buffer::upload) | CPU | |
//! | `glBufferSubData` | [`window::gles::Buffer::update`](crate::window::gles::Buffer::update) | CPU | |
//! | `glCheckFramebufferStatus` | [`window::gles::Gl::framebuffer_complete`](crate::window::gles::Gl::framebuffer_complete) | CPU | |
//! | `glClear` | [`window::gles::Gl::clear`](crate::window::gles::Gl::clear) | CPU | |
//! | `glClearColor` | [`window::gles::State.clear_color`](crate::window::gles::State#structfield.clear_color) | CPU | |
//! | `glClearDepthf` | [`window::gles::State.clear_depth`](crate::window::gles::State#structfield.clear_depth) | CPU | |
//! | `glClearStencil` | [`window::gles::State.clear_stencil`](crate::window::gles::State#structfield.clear_stencil) | CPU | |
//! | `glColor4f` | [`window::gles::Fixed.color`](crate::window::gles::Fixed#structfield.color) | CPU | |
//! | `glColorMask` | [`window::gles::State.color_mask`](crate::window::gles::State#structfield.color_mask) | CPU | |
//! | `glCompileShader` | [`window::gles::Shader::compile`](crate::window::gles::Shader::compile) | Limited | |
//! | `glCreateProgram` | [`window::gles::Program::link`](crate::window::gles::Program::link) | Limited | |
//! | `glCreateShader` | [`window::gles::Shader::compile`](crate::window::gles::Shader::compile) | Limited | |
//! | `glCullFace` | [`window::gles::State.cull`](crate::window::gles::State#structfield.cull) | CPU | |
//! | `glDeleteBuffers` | [`std::mem::drop`] | Ownership | |
//! | `glDeleteFramebuffers` | [`std::mem::drop`] | Ownership | |
//! | `glDeleteProgram` | [`std::mem::drop`] | Ownership | |
//! | `glDeleteRenderbuffers` | [`std::mem::drop`] | Ownership | |
//! | `glDeleteShader` | [`std::mem::drop`] | Ownership | |
//! | `glDeleteTextures` | [`std::mem::drop`] | Ownership | |
//! | `glDeleteVertexArrays` | [`std::mem::drop`] | Ownership | |
//! | `glDepthFunc` | [`window::gles::State.depth_test`](crate::window::gles::State#structfield.depth_test) | CPU | |
//! | `glDepthMask` | [`window::gles::State.depth_mask`](crate::window::gles::State#structfield.depth_mask) | CPU | |
//! | `glDepthRangef` | [`window::gles::State.depth_range`](crate::window::gles::State#structfield.depth_range) | CPU | |
//! | `glDetachShader` | [`window::gles::Program::link`](crate::window::gles::Program::link) | Limited | The linked program owns the compiled stages. Relink to change them. |
//! | `glDisable` | [`window::gles::State`](crate::window::gles::State) | CPU | |
//! | `glDisableVertexAttribArray` | [`window::gles::VertexArray::enable`](crate::window::gles::VertexArray::enable) | CPU | |
//! | `glDrawArrays` | [`window::gles::Gl::draw_arrays`](crate::window::gles::Gl::draw_arrays) | CPU | |
//! | `glDrawElements` | [`window::gles::Gl::draw_elements`](crate::window::gles::Gl::draw_elements) | CPU | |
//! | `glEnable` | [`window::gles::State`](crate::window::gles::State) | CPU | |
//! | `glEnableClientState` | [`window::gles::VertexArray::enable`](crate::window::gles::VertexArray::enable) | CPU | |
//! | `glEnableVertexAttribArray` | [`window::gles::VertexArray::enable`](crate::window::gles::VertexArray::enable) | CPU | |
//! | `glFinish` | [`window::gles::Gl::finish`](crate::window::gles::Gl::finish) | CPU | |
//! | `glFlush` | [`window::gles::Gl::finish`](crate::window::gles::Gl::finish) | CPU | |
//! | `glFramebufferRenderbuffer` | [`window::gles::Framebuffer::attach`](crate::window::gles::Framebuffer::attach) | CPU | |
//! | `glFramebufferTexture2D` | [`window::gles::Texture::level`](crate::window::gles::Texture::level) | CPU | Attach a mip level as a renderbuffer. |
//! | `glFrontFace` | [`window::gles::State.front_face`](crate::window::gles::State#structfield.front_face) | CPU | |
//! | `glGenBuffers` | [`window::gles::Buffer`](crate::window::gles::Buffer) | CPU | Create a default buffer. |
//! | `glGenFramebuffers` | [`window::gles::Framebuffer`](crate::window::gles::Framebuffer) | CPU | Create a default framebuffer. |
//! | `glGenRenderbuffers` | [`window::gles::Renderbuffer::new`](crate::window::gles::Renderbuffer::new) | CPU | |
//! | `glGenTextures` | [`window::gles::Texture::rgba`](crate::window::gles::Texture::rgba) | CPU | |
//! | `glGenVertexArrays` | [`window::gles::VertexArray`](crate::window::gles::VertexArray) | CPU | Create a default vertex array. |
//! | `glGenerateMipmap` | [`window::gles::Texture::generate_mipmap`](crate::window::gles::Texture::generate_mipmap) | CPU | |
//! | `glGetActiveAttrib` | [`window::gles::Program::attributes`](crate::window::gles::Program::attributes) | CPU | |
//! | `glGetActiveUniform` | [`window::gles::Program::uniforms`](crate::window::gles::Program::uniforms) | CPU | |
//! | `glGetAttribLocation` | [`window::gles::Program::attribute_location`](crate::window::gles::Program::attribute_location) | CPU | |
//! | `glGetBufferParameteriv` | [`window::gles::Buffer::size`](crate::window::gles::Buffer::size) | Limited | Buffer size in bytes. |
//! | `glGetError` | [`std::result::Result::err`] | CPU | Errors are returned directly. |
//! | `glGetFloatv` | [`window::gles::State`](crate::window::gles::State) | CPU | |
//! | `glGetIntegerv` | [`window::gles::State`](crate::window::gles::State) | Limited | Also use Gl::vertices for the active array. |
//! | `glGetProgramInfoLog` | [`window::gles::Diagnostic`](crate::window::gles::Diagnostic) | Limited | |
//! | `glGetProgramiv` | [`window::gles::Program::link`](crate::window::gles::Program::link) | Limited | Linking returns a program or diagnostic. |
//! | `glGetShaderInfoLog` | [`window::gles::Diagnostic`](crate::window::gles::Diagnostic) | Limited | |
//! | `glGetShaderiv` | [`window::gles::Shader::compile`](crate::window::gles::Shader::compile) | Limited | Compilation returns a shader or diagnostic. |
//! | `glGetString` | [`window::gles::Gl::version`](crate::window::gles::Gl::version) | Limited | Also see Gl::renderer. |
//! | `glGetUniformLocation` | [`window::gles::Program::uniform_location`](crate::window::gles::Program::uniform_location) | CPU | |
//! | `glHint` | [`window::gles::Texture.mipmap_hint`](crate::window::gles::Texture#structfield.mipmap_hint) | Limited | Mipmap generation quality only. |
//! | `glIsEnabled` | [`window::gles::State`](crate::window::gles::State) | CPU | |
//! | `glIsVertexArray` | [`window::gles::VertexArray::same_array`](crate::window::gles::VertexArray::same_array) | CPU | Handle ownership enforces lifetime. Compare identities by reference. |
//! | `glLineWidth` | [`window::gles::State.line_width`](crate::window::gles::State#structfield.line_width) | CPU | |
//! | `glLinkProgram` | [`window::gles::Program::link`](crate::window::gles::Program::link) | Limited | |
//! | `glLoadIdentity` | [`window::gles::Matrix::IDENTITY`](crate::window::gles::Matrix::IDENTITY) | CPU | |
//! | `glMatrixMode` | [`window::gles::Fixed`](crate::window::gles::Fixed) | CPU | Use projection and model_view directly. |
//! | `glOrthof` | [`window::gles::Matrix::ortho`](crate::window::gles::Matrix::ortho) | CPU | |
//! | `glPixelStorei` | [`window::gles::State.pack_alignment`](crate::window::gles::State#structfield.pack_alignment) | CPU | Also use unpack_alignment when uploading. |
//! | `glPolygonOffset` | [`window::gles::State.polygon_offset`](crate::window::gles::State#structfield.polygon_offset) | CPU | |
//! | `glReadPixels` | [`window::gles::Gl::read_pixels`](crate::window::gles::Gl::read_pixels) | CPU | |
//! | `glRenderbufferStorage` | [`window::gles::Renderbuffer::new`](crate::window::gles::Renderbuffer::new) | CPU | |
//! | `glSampleCoverage` | [`window::gles::State.sample_coverage`](crate::window::gles::State#structfield.sample_coverage) | CPU | |
//! | `glScissor` | [`window::gles::State.scissor`](crate::window::gles::State#structfield.scissor) | CPU | |
//! | `glShaderSource` | [`window::gles::Shader::compile`](crate::window::gles::Shader::compile) | Limited | |
//! | `glStencilFunc` | [`window::gles::Stencil`](crate::window::gles::Stencil) | CPU | |
//! | `glStencilMask` | [`window::gles::State.stencil_mask`](crate::window::gles::State#structfield.stencil_mask) | CPU | |
//! | `glStencilOp` | [`window::gles::StencilOp`](crate::window::gles::StencilOp) | CPU | |
//! | `glTexCoordPointer` | [`window::gles::VertexArray::set_attribute`](crate::window::gles::VertexArray::set_attribute) | CPU | |
//! | `glTexImage2D` | [`window::gles::Texture::rgba`](crate::window::gles::Texture::rgba) | CPU | |
//! | `glTexParameterf` | [`window::gles::Texture`](crate::window::gles::Texture) | CPU | |
//! | `glTexParameteri` | [`window::gles::Texture`](crate::window::gles::Texture) | CPU | |
//! | `glTexSubImage2D` | [`window::gles::Texture::sub_image`](crate::window::gles::Texture::sub_image) | CPU | |
//! | `glUniform1f` | [`window::gles::Program::set_floats`](crate::window::gles::Program::set_floats) | Limited | |
//! | `glUniform1fv` | [`window::gles::Program::set_floats`](crate::window::gles::Program::set_floats) | Limited | |
//! | `glUniform1i` | [`window::gles::Program::set_integers`](crate::window::gles::Program::set_integers) | Limited | |
//! | `glUniform1iv` | [`window::gles::Program::set_integers`](crate::window::gles::Program::set_integers) | Limited | |
//! | `glUniform2f` | [`window::gles::Program::set_floats`](crate::window::gles::Program::set_floats) | Limited | |
//! | `glUniform2fv` | [`window::gles::Program::set_floats`](crate::window::gles::Program::set_floats) | Limited | |
//! | `glUniform2i` | [`window::gles::Program::set_integers`](crate::window::gles::Program::set_integers) | Limited | |
//! | `glUniform2iv` | [`window::gles::Program::set_integers`](crate::window::gles::Program::set_integers) | Limited | |
//! | `glUniform3f` | [`window::gles::Program::set_floats`](crate::window::gles::Program::set_floats) | Limited | |
//! | `glUniform3fv` | [`window::gles::Program::set_floats`](crate::window::gles::Program::set_floats) | Limited | |
//! | `glUniform3i` | [`window::gles::Program::set_integers`](crate::window::gles::Program::set_integers) | Limited | |
//! | `glUniform3iv` | [`window::gles::Program::set_integers`](crate::window::gles::Program::set_integers) | Limited | |
//! | `glUniform4f` | [`window::gles::Program::set_floats`](crate::window::gles::Program::set_floats) | Limited | |
//! | `glUniform4fv` | [`window::gles::Program::set_floats`](crate::window::gles::Program::set_floats) | Limited | |
//! | `glUniform4i` | [`window::gles::Program::set_integers`](crate::window::gles::Program::set_integers) | Limited | |
//! | `glUniform4iv` | [`window::gles::Program::set_integers`](crate::window::gles::Program::set_integers) | Limited | |
//! | `glUniformMatrix2fv` | [`window::gles::Program::set_floats`](crate::window::gles::Program::set_floats) | Limited | |
//! | `glUniformMatrix3fv` | [`window::gles::Program::set_floats`](crate::window::gles::Program::set_floats) | Limited | |
//! | `glUniformMatrix4fv` | [`window::gles::Program::set_floats`](crate::window::gles::Program::set_floats) | Limited | |
//! | `glUseProgram` | [`window::gles::Gl::use_program`](crate::window::gles::Gl::use_program) | Limited | |
//! | `glValidateProgram` | [`window::gles::Gl::validate_program`](crate::window::gles::Gl::validate_program) | Limited | |
//! | `glVertexAttribPointer` | [`window::gles::VertexArray::set_attribute`](crate::window::gles::VertexArray::set_attribute) | CPU | |
//! | `glVertexPointer` | [`window::gles::VertexArray::set_attribute`](crate::window::gles::VertexArray::set_attribute) | CPU | |
//! | `glViewport` | [`window::gles::State.viewport`](crate::window::gles::State#structfield.viewport) | CPU | |
//!
//! ## Vulkan software presentation
//!
//! This is a CPU presentation API. Command lookup returns typed identifiers. The software instance has no shaders or native driver. Hardware creation explicitly reports IncompatibleDriver.
//!
//! | Android name | Rust API | Boundary | Notes |
//! |---|---|---|---|
//! | `vkAcquireNextImage2KHR` | [`window::vulkan::Swapchain::acquire`](crate::window::vulkan::Swapchain::acquire) | CPU | |
//! | `vkAcquireNextImageKHR` | [`window::vulkan::Swapchain::acquire`](crate::window::vulkan::Swapchain::acquire) | CPU | |
//! | `vkAllocateMemory` | [`window::vulkan::Device::allocate_memory`](crate::window::vulkan::Device::allocate_memory) | CPU | |
//! | `vkCreateAndroidSurfaceKHR` | [`window::vulkan::Surface::new`](crate::window::vulkan::Surface::new) | CPU | |
//! | `vkCreateDevice` | [`window::vulkan::PhysicalDevice::create_device`](crate::window::vulkan::PhysicalDevice::create_device) | CPU | |
//! | `vkCreateInstance` | [`window::vulkan::Instance::software`](crate::window::vulkan::Instance::software) | CPU | |
//! | `vkCreateSwapchainKHR` | [`window::vulkan::Surface::create_swapchain`](crate::window::vulkan::Surface::create_swapchain) | CPU | |
//! | `vkDestroyDevice` | [`std::mem::drop`] | Ownership | |
//! | `vkDestroyInstance` | [`std::mem::drop`] | Ownership | |
//! | `vkDestroySurfaceKHR` | [`window::vulkan::Surface::destroy`](crate::window::vulkan::Surface::destroy) | CPU | |
//! | `vkDestroySwapchainKHR` | [`window::vulkan::Swapchain::retire`](crate::window::vulkan::Swapchain::retire) | CPU | |
//! | `vkDeviceWaitIdle` | [`window::vulkan::Device::wait_idle`](crate::window::vulkan::Device::wait_idle) | CPU | |
//! | `vkEnumerateDeviceExtensionProperties` | [`window::vulkan::DEVICE_EXTENSIONS`](crate::window::vulkan::DEVICE_EXTENSIONS) | CPU | |
//! | `vkEnumerateInstanceExtensionProperties` | [`window::vulkan::INSTANCE_EXTENSIONS`](crate::window::vulkan::INSTANCE_EXTENSIONS) | CPU | |
//! | `vkEnumerateInstanceLayerProperties` | [`window::vulkan::Instance::layers`](crate::window::vulkan::Instance::layers) | CPU | |
//! | `vkEnumerateInstanceVersion` | [`window::vulkan::API_VERSION`](crate::window::vulkan::API_VERSION) | CPU | |
//! | `vkEnumeratePhysicalDevices` | [`window::vulkan::Instance::devices`](crate::window::vulkan::Instance::devices) | CPU | |
//! | `vkFreeMemory` | [`std::mem::drop`] | Ownership | |
//! | `vkGetAndroidHardwareBufferPropertiesANDROID` | [`window::vulkan::DeviceMemory::properties`](crate::window::vulkan::DeviceMemory::properties) | CPU | |
//! | `vkGetDeviceProcAddr` | [`window::vulkan::Command::lookup`](crate::window::vulkan::Command::lookup) | CPU | No function addresses. |
//! | `vkGetDeviceQueue` | [`window::vulkan::Device::queue`](crate::window::vulkan::Device::queue) | CPU | |
//! | `vkGetDeviceQueue2` | [`window::vulkan::Device::queue`](crate::window::vulkan::Device::queue) | CPU | |
//! | `vkGetInstanceProcAddr` | [`window::vulkan::Command::lookup`](crate::window::vulkan::Command::lookup) | CPU | No function addresses. |
//! | `vkGetMemoryAndroidHardwareBufferANDROID` | [`window::vulkan::DeviceMemory::hardware_buffer`](crate::window::vulkan::DeviceMemory::hardware_buffer) | CPU | |
//! | `vkGetPhysicalDeviceFeatures` | [`window::vulkan::PhysicalDevice::properties`](crate::window::vulkan::PhysicalDevice::properties) | CPU | |
//! | `vkGetPhysicalDeviceMemoryProperties` | [`window::vulkan::PhysicalDevice::properties`](crate::window::vulkan::PhysicalDevice::properties) | CPU | |
//! | `vkGetPhysicalDevicePresentRectanglesKHR` | [`window::vulkan::Surface::present_rectangle`](crate::window::vulkan::Surface::present_rectangle) | CPU | |
//! | `vkGetPhysicalDeviceProperties` | [`window::vulkan::PhysicalDevice::properties`](crate::window::vulkan::PhysicalDevice::properties) | CPU | |
//! | `vkGetPhysicalDeviceQueueFamilyProperties` | [`window::vulkan::PhysicalDevice::properties`](crate::window::vulkan::PhysicalDevice::properties) | CPU | |
//! | `vkGetPhysicalDeviceSurfaceCapabilities2KHR` | [`window::vulkan::Surface::capabilities`](crate::window::vulkan::Surface::capabilities) | CPU | |
//! | `vkGetPhysicalDeviceSurfaceCapabilitiesKHR` | [`window::vulkan::Surface::capabilities`](crate::window::vulkan::Surface::capabilities) | CPU | |
//! | `vkGetPhysicalDeviceSurfaceFormats2KHR` | [`window::vulkan::Capabilities.formats`](crate::window::vulkan::Capabilities#structfield.formats) | CPU | |
//! | `vkGetPhysicalDeviceSurfaceFormatsKHR` | [`window::vulkan::Capabilities.formats`](crate::window::vulkan::Capabilities#structfield.formats) | CPU | |
//! | `vkGetPhysicalDeviceSurfacePresentModesKHR` | [`window::vulkan::Capabilities.modes`](crate::window::vulkan::Capabilities#structfield.modes) | CPU | |
//! | `vkGetPhysicalDeviceSurfaceSupportKHR` | [`window::vulkan::Surface::supports`](crate::window::vulkan::Surface::supports) | CPU | |
//! | `vkGetSwapchainImagesKHR` | [`window::vulkan::Swapchain::images`](crate::window::vulkan::Swapchain::images) | CPU | |
//! | `vkQueuePresentKHR` | [`window::vulkan::Queue::present`](crate::window::vulkan::Queue::present) | CPU | |
//! | `vkQueueSubmit` | [`window::vulkan::Queue::submit`](crate::window::vulkan::Queue::submit) | CPU | |
//! | `vkQueueWaitIdle` | [`window::vulkan::Queue::wait_idle`](crate::window::vulkan::Queue::wait_idle) | CPU | |
//!
//! ## Camera and MIDI
//!
//! Camera discovery starts disconnected. Supply a Rust source via Manager::connect, then call Session::tick for each repeating capture. A window is the output target. MIDI is a local, virtual loopback device.
//!
//! | Android name | Rust API | Boundary | Notes |
//! |---|---|---|---|
//! | `ACameraCaptureSession_abortCaptures` | [`media::camera::Session::abort_captures`](crate::media::camera::Session::abort_captures) | Local | |
//! | `ACameraCaptureSession_capture` | [`media::camera::Session::capture`](crate::media::camera::Session::capture) | Local | |
//! | `ACameraCaptureSession_close` | [`media::camera::Session::close`](crate::media::camera::Session::close) | Local | |
//! | `ACameraCaptureSession_getDevice` | [`media::camera::Session::device`](crate::media::camera::Session::device) | Local | |
//! | `ACameraCaptureSession_setRepeatingRequest` | [`media::camera::Session::set_repeating`](crate::media::camera::Session::set_repeating) | Local | |
//! | `ACameraCaptureSession_stopRepeating` | [`media::camera::Session::stop_repeating`](crate::media::camera::Session::stop_repeating) | Local | |
//! | `ACameraDevice_close` | [`media::camera::Device::close`](crate::media::camera::Device::close) | Local | |
//! | `ACameraDevice_createCaptureRequest` | [`media::camera::Device::request`](crate::media::camera::Device::request) | Local | |
//! | `ACameraDevice_createCaptureSession` | [`media::camera::Device::session`](crate::media::camera::Device::session) | Local | |
//! | `ACameraDevice_createCaptureSessionWithSessionParameters` | [`media::camera::Device::session`](crate::media::camera::Device::session) | Local | |
//! | `ACameraDevice_getId` | [`media::camera::Device::id`](crate::media::camera::Device::id) | Local | |
//! | `ACameraDevice_isSessionConfigurationSupported` | [`media::camera::Device::supports`](crate::media::camera::Device::supports) | Local | |
//! | `ACameraManager_create` | [`media::camera::Manager`](crate::media::camera::Manager) | Local | |
//! | `ACameraManager_delete` | [`std::mem::drop`] | Ownership | |
//! | `ACameraManager_deleteCameraIdList` | [`std::mem::drop`] | Ownership | |
//! | `ACameraManager_getCameraCharacteristics` | [`media::camera::Manager::characteristics`](crate::media::camera::Manager::characteristics) | Local | |
//! | `ACameraManager_getCameraIdList` | [`media::camera::Manager::ids`](crate::media::camera::Manager::ids) | Local | |
//! | `ACameraManager_openCamera` | [`media::camera::Manager::open`](crate::media::camera::Manager::open) | Local | |
//! | `ACameraManager_registerAvailabilityCallback` | [`media::camera::Manager::register`](crate::media::camera::Manager::register) | Local | |
//! | `ACameraManager_unregisterAvailabilityCallback` | [`media::camera::Manager::unregister`](crate::media::camera::Manager::unregister) | Local | |
//! | `ACameraMetadata_copy` | [`std::clone::Clone::clone`] | Ownership | |
//! | `ACameraMetadata_free` | [`std::mem::drop`] | Ownership | |
//! | `ACameraMetadata_getAllTags` | [`media::camera::Metadata::tags`](crate::media::camera::Metadata::tags) | Rust | |
//! | `ACameraMetadata_getConstEntry` | [`media::camera::Metadata::get`](crate::media::camera::Metadata::get) | Rust | |
//! | `ACameraMetadata_isLogicalMultiCamera` | [`media::camera::Metadata::is_logical_multi_camera`](crate::media::camera::Metadata::is_logical_multi_camera) | Rust | |
//! | `ACameraOutputTarget_create` | [`window::NativeWindow`](crate::window::NativeWindow) | Ownership | Clone the shared window. |
//! | `ACameraOutputTarget_free` | [`std::mem::drop`] | Ownership | |
//! | `ACaptureRequest_addTarget` | [`media::camera::Targets::add`](crate::media::camera::Targets::add) | Rust | |
//! | `ACaptureRequest_copy` | [`std::clone::Clone::clone`] | Ownership | |
//! | `ACaptureRequest_free` | [`std::mem::drop`] | Ownership | |
//! | `ACaptureRequest_getAllTags` | [`media::camera::Metadata::tags`](crate::media::camera::Metadata::tags) | Rust | |
//! | `ACaptureRequest_getConstEntry` | [`media::camera::Metadata::get`](crate::media::camera::Metadata::get) | Rust | |
//! | `ACaptureRequest_removeTarget` | [`media::camera::Targets::remove`](crate::media::camera::Targets::remove) | Rust | |
//! | `ACaptureRequest_setEntry_double` | [`media::camera::Metadata::set`](crate::media::camera::Metadata::set) | Rust | |
//! | `ACaptureRequest_setEntry_float` | [`media::camera::Metadata::set`](crate::media::camera::Metadata::set) | Rust | |
//! | `ACaptureRequest_setEntry_i32` | [`media::camera::Metadata::set`](crate::media::camera::Metadata::set) | Rust | |
//! | `ACaptureRequest_setEntry_i64` | [`media::camera::Metadata::set`](crate::media::camera::Metadata::set) | Rust | |
//! | `ACaptureRequest_setEntry_rational` | [`media::camera::Metadata::set`](crate::media::camera::Metadata::set) | Rust | |
//! | `ACaptureRequest_setEntry_u8` | [`media::camera::Metadata::set`](crate::media::camera::Metadata::set) | Rust | |
//! | `ACaptureSessionOutputContainer_add` | [`media::camera::Targets::add`](crate::media::camera::Targets::add) | Rust | |
//! | `ACaptureSessionOutputContainer_create` | [`media::camera::Targets`](crate::media::camera::Targets) | Rust | |
//! | `ACaptureSessionOutputContainer_free` | [`std::mem::drop`] | Ownership | |
//! | `ACaptureSessionOutputContainer_remove` | [`media::camera::Targets::remove`](crate::media::camera::Targets::remove) | Rust | |
//! | `ACaptureSessionOutput_create` | [`window::NativeWindow`](crate::window::NativeWindow) | Ownership | Clone the shared window. |
//! | `ACaptureSessionOutput_free` | [`std::mem::drop`] | Ownership | |
//! | `AMidiDevice_fromJava` | [`media::midi::Device`](crate::media::midi::Device) | No JNI | Construct with Default. |
//! | `AMidiDevice_getDefaultProtocol` | [`media::midi::Device::DEFAULT_PROTOCOL`](crate::media::midi::Device::DEFAULT_PROTOCOL) | Local | |
//! | `AMidiDevice_getNumInputPorts` | [`media::midi::Device::INPUT_PORTS`](crate::media::midi::Device::INPUT_PORTS) | Local | |
//! | `AMidiDevice_getNumOutputPorts` | [`media::midi::Device::OUTPUT_PORTS`](crate::media::midi::Device::OUTPUT_PORTS) | Local | |
//! | `AMidiDevice_getType` | [`media::midi::Device::DEVICE_TYPE_VIRTUAL`](crate::media::midi::Device::DEVICE_TYPE_VIRTUAL) | Local | |
//! | `AMidiDevice_release` | [`std::mem::drop`] | Ownership | |
//! | `AMidiInputPort_close` | [`std::mem::drop`] | Ownership | |
//! | `AMidiInputPort_open` | [`media::midi::Device::input`](crate::media::midi::Device::input) | Local | |
//! | `AMidiInputPort_send` | [`media::midi::InputPort::send`](crate::media::midi::InputPort::send) | Local | |
//! | `AMidiInputPort_sendFlush` | [`media::midi::InputPort::flush`](crate::media::midi::InputPort::flush) | Local | |
//! | `AMidiInputPort_sendWithTimestamp` | [`media::midi::InputPort::send_at`](crate::media::midi::InputPort::send_at) | Local | |
//! | `AMidiOutputPort_close` | [`std::mem::drop`] | Ownership | |
//! | `AMidiOutputPort_open` | [`media::midi::Device::output`](crate::media::midi::Device::output) | Local | |
//! | `AMidiOutputPort_receive` | [`media::midi::OutputPort::receive_into`](crate::media::midi::OutputPort::receive_into) | Local | |
//!
//! ## Audio streams
//!
//! Edit StreamBuilder::config before opening. Stream::config reports the resolved settings. The clocked worker uses a Rust endpoint. Its default discards output and fills input with silence. Routing and policy fields do not change host settings.
//!
//! | Android name | Rust API | Boundary | Notes |
//! |---|---|---|---|
//! | `AAudioStreamBuilder_delete` | [`std::mem::drop`] | Ownership | |
//! | `AAudioStreamBuilder_openStream` | [`media::audio::StreamBuilder::open`](crate::media::audio::StreamBuilder::open) | Local | |
//! | `AAudioStreamBuilder_setAllowedCapturePolicy` | [`media::audio::Config.allowed_capture_policy`](crate::media::audio::Config#structfield.allowed_capture_policy) | Local | |
//! | `AAudioStreamBuilder_setAttributionTag` | [`media::audio::Config.attribution_tag`](crate::media::audio::Config#structfield.attribution_tag) | Local | |
//! | `AAudioStreamBuilder_setBufferCapacityInFrames` | [`media::audio::Config.capacity`](crate::media::audio::Config#structfield.capacity) | Local | |
//! | `AAudioStreamBuilder_setChannelCount` | [`media::audio::Config::set_channels`](crate::media::audio::Config::set_channels) | Local | |
//! | `AAudioStreamBuilder_setChannelMask` | [`media::audio::Config::set_channel_mask`](crate::media::audio::Config::set_channel_mask) | Local | |
//! | `AAudioStreamBuilder_setContentType` | [`media::audio::Config.content_type`](crate::media::audio::Config#structfield.content_type) | Local | |
//! | `AAudioStreamBuilder_setDataCallback` | [`media::audio::StreamBuilder::data_callback`](crate::media::audio::StreamBuilder::data_callback) | Local | |
//! | `AAudioStreamBuilder_setDeviceId` | [`media::audio::Config.device_id`](crate::media::audio::Config#structfield.device_id) | Local | |
//! | `AAudioStreamBuilder_setDirection` | [`media::audio::Config.direction`](crate::media::audio::Config#structfield.direction) | Local | |
//! | `AAudioStreamBuilder_setErrorCallback` | [`media::audio::StreamBuilder::error_callback`](crate::media::audio::StreamBuilder::error_callback) | Local | |
//! | `AAudioStreamBuilder_setFormat` | [`media::audio::Config.format`](crate::media::audio::Config#structfield.format) | Local | |
//! | `AAudioStreamBuilder_setFramesPerDataCallback` | [`media::audio::Config.frames_per_callback`](crate::media::audio::Config#structfield.frames_per_callback) | Local | |
//! | `AAudioStreamBuilder_setInputPreset` | [`media::audio::Config.input_preset`](crate::media::audio::Config#structfield.input_preset) | Local | |
//! | `AAudioStreamBuilder_setIsContentSpatialized` | [`media::audio::Config.content_spatialized`](crate::media::audio::Config#structfield.content_spatialized) | Local | |
//! | `AAudioStreamBuilder_setPackageName` | [`media::audio::Config.package_name`](crate::media::audio::Config#structfield.package_name) | Local | |
//! | `AAudioStreamBuilder_setPerformanceMode` | [`media::audio::Config.performance`](crate::media::audio::Config#structfield.performance) | Local | |
//! | `AAudioStreamBuilder_setPrivacySensitive` | [`media::audio::Config.privacy_sensitive`](crate::media::audio::Config#structfield.privacy_sensitive) | Local | |
//! | `AAudioStreamBuilder_setSampleRate` | [`media::audio::Config.sample_rate`](crate::media::audio::Config#structfield.sample_rate) | Local | |
//! | `AAudioStreamBuilder_setSessionId` | [`media::audio::Config.session_id`](crate::media::audio::Config#structfield.session_id) | Local | |
//! | `AAudioStreamBuilder_setSharingMode` | [`media::audio::Config.sharing`](crate::media::audio::Config#structfield.sharing) | Local | |
//! | `AAudioStreamBuilder_setSpatializationBehavior` | [`media::audio::Config.spatialization_behavior`](crate::media::audio::Config#structfield.spatialization_behavior) | Local | |
//! | `AAudioStreamBuilder_setUsage` | [`media::audio::Config.usage`](crate::media::audio::Config#structfield.usage) | Local | |
//! | `AAudioStream_close` | [`media::audio::Stream::close`](crate::media::audio::Stream::close) | Local | |
//! | `AAudioStream_getAllowedCapturePolicy` | [`media::audio::Config.allowed_capture_policy`](crate::media::audio::Config#structfield.allowed_capture_policy) | Local | |
//! | `AAudioStream_getBufferCapacityInFrames` | [`media::audio::Config.capacity`](crate::media::audio::Config#structfield.capacity) | Local | |
//! | `AAudioStream_getBufferSizeInFrames` | [`media::audio::Stream::buffer_size`](crate::media::audio::Stream::buffer_size) | Local | |
//! | `AAudioStream_getChannelCount` | [`media::audio::Config.channels`](crate::media::audio::Config#structfield.channels) | Local | |
//! | `AAudioStream_getChannelMask` | [`media::audio::Config.channel_mask`](crate::media::audio::Config#structfield.channel_mask) | Local | |
//! | `AAudioStream_getContentType` | [`media::audio::Config.content_type`](crate::media::audio::Config#structfield.content_type) | Local | |
//! | `AAudioStream_getDeviceId` | [`media::audio::Config.device_id`](crate::media::audio::Config#structfield.device_id) | Local | |
//! | `AAudioStream_getDirection` | [`media::audio::Config.direction`](crate::media::audio::Config#structfield.direction) | Local | |
//! | `AAudioStream_getFormat` | [`media::audio::Config.format`](crate::media::audio::Config#structfield.format) | Local | |
//! | `AAudioStream_getFramesPerBurst` | [`media::audio::Config::frames_per_burst`](crate::media::audio::Config::frames_per_burst) | Local | |
//! | `AAudioStream_getFramesPerDataCallback` | [`media::audio::Config.frames_per_callback`](crate::media::audio::Config#structfield.frames_per_callback) | Local | |
//! | `AAudioStream_getFramesRead` | [`media::audio::Stats.frames_read`](crate::media::audio::Stats#structfield.frames_read) | Local | |
//! | `AAudioStream_getFramesWritten` | [`media::audio::Stats.frames_written`](crate::media::audio::Stats#structfield.frames_written) | Local | |
//! | `AAudioStream_getHardwareChannelCount` | [`media::audio::Config.channels`](crate::media::audio::Config#structfield.channels) | Local | Endpoint format. |
//! | `AAudioStream_getHardwareFormat` | [`media::audio::Config.format`](crate::media::audio::Config#structfield.format) | Local | Endpoint format. |
//! | `AAudioStream_getHardwareSampleRate` | [`media::audio::Config.sample_rate`](crate::media::audio::Config#structfield.sample_rate) | Local | Endpoint format. |
//! | `AAudioStream_getInputPreset` | [`media::audio::Config.input_preset`](crate::media::audio::Config#structfield.input_preset) | Local | |
//! | `AAudioStream_getPerformanceMode` | [`media::audio::Config.performance`](crate::media::audio::Config#structfield.performance) | Local | |
//! | `AAudioStream_getSampleRate` | [`media::audio::Config.sample_rate`](crate::media::audio::Config#structfield.sample_rate) | Local | |
//! | `AAudioStream_getSessionId` | [`media::audio::Config.session_id`](crate::media::audio::Config#structfield.session_id) | Local | |
//! | `AAudioStream_getSharingMode` | [`media::audio::Config.sharing`](crate::media::audio::Config#structfield.sharing) | Local | |
//! | `AAudioStream_getSpatializationBehavior` | [`media::audio::Config.spatialization_behavior`](crate::media::audio::Config#structfield.spatialization_behavior) | Local | |
//! | `AAudioStream_getState` | [`media::audio::Stream::state`](crate::media::audio::Stream::state) | Local | |
//! | `AAudioStream_getTimestamp` | [`media::audio::Stream::timestamp`](crate::media::audio::Stream::timestamp) | Local | |
//! | `AAudioStream_getUsage` | [`media::audio::Config.usage`](crate::media::audio::Config#structfield.usage) | Local | |
//! | `AAudioStream_getXRunCount` | [`media::audio::Stats.xruns`](crate::media::audio::Stats#structfield.xruns) | Local | |
//! | `AAudioStream_isContentSpatialized` | [`media::audio::Config.content_spatialized`](crate::media::audio::Config#structfield.content_spatialized) | Local | |
//! | `AAudioStream_isPrivacySensitive` | [`media::audio::Config.privacy_sensitive`](crate::media::audio::Config#structfield.privacy_sensitive) | Local | |
//! | `AAudioStream_read` | [`media::audio::Stream::read`](crate::media::audio::Stream::read) | Local | |
//! | `AAudioStream_release` | [`media::audio::Stream::close`](crate::media::audio::Stream::close) | Local | |
//! | `AAudioStream_requestFlush` | [`media::audio::Stream::flush`](crate::media::audio::Stream::flush) | Local | |
//! | `AAudioStream_requestPause` | [`media::audio::Stream::pause`](crate::media::audio::Stream::pause) | Local | |
//! | `AAudioStream_requestStart` | [`media::audio::Stream::start`](crate::media::audio::Stream::start) | Local | |
//! | `AAudioStream_requestStop` | [`media::audio::Stream::stop`](crate::media::audio::Stream::stop) | Local | |
//! | `AAudioStream_setBufferSizeInFrames` | [`media::audio::Stream::set_buffer_size`](crate::media::audio::Stream::set_buffer_size) | Local | |
//! | `AAudioStream_waitForStateChange` | [`media::audio::Stream::wait_for_state_change`](crate::media::audio::Stream::wait_for_state_change) | Local | |
//! | `AAudioStream_write` | [`media::audio::Stream::write`](crate::media::audio::Stream::write) | Local | |
//! | `AAudio_convertResultToText` | [`media::audio::result_to_text`](crate::media::audio::result_to_text) | Rust | |
//! | `AAudio_convertStreamStateToText` | [`media::audio::State::as_str`](crate::media::audio::State::as_str) | Rust | |
//! | `AAudio_createStreamBuilder` | [`media::audio::StreamBuilder`](crate::media::audio::StreamBuilder) | Rust | |
//!
//! ## OpenSL ES and OpenMAX AL
//!
//! OpenSL ES offers PCM playback and recording with bounded queues and Rust callbacks. OpenMAX AL implements the engine and output mix lifecycle. Its media player and device-specific interfaces are unavailable.
//!
//! | Android name | Rust API | Boundary | Notes |
//! |---|---|---|---|
//! | `SL_IID_ANDROIDCONFIGURATION` | [`media::opensles::Interface::AndroidConfiguration`](crate::media::opensles::Interface::AndroidConfiguration) | Identifier | An identifier alone does not provide an interface. |
//! | `SL_IID_ANDROIDSIMPLEBUFFERQUEUE` | [`media::opensles::Interface::AndroidSimpleBufferQueue`](crate::media::opensles::Interface::AndroidSimpleBufferQueue) | Identifier | An identifier alone does not provide an interface. |
//! | `SL_IID_BUFFERQUEUE` | [`media::opensles::Interface::BufferQueue`](crate::media::opensles::Interface::BufferQueue) | Identifier | An identifier alone does not provide an interface. |
//! | `SL_IID_ENGINE` | [`media::opensles::Interface::Engine`](crate::media::opensles::Interface::Engine) | Identifier | An identifier alone does not provide an interface. |
//! | `SL_IID_OUTPUTMIX` | [`media::opensles::Interface::OutputMix`](crate::media::opensles::Interface::OutputMix) | Identifier | An identifier alone does not provide an interface. |
//! | `SL_IID_PLAY` | [`media::opensles::Interface::Play`](crate::media::opensles::Interface::Play) | Identifier | An identifier alone does not provide an interface. |
//! | `SL_IID_RECORD` | [`media::opensles::Interface::Record`](crate::media::opensles::Interface::Record) | Identifier | An identifier alone does not provide an interface. |
//! | `SL_IID_VOLUME` | [`media::opensles::Interface::Volume`](crate::media::opensles::Interface::Volume) | Identifier | An identifier alone does not provide an interface. |
//! | `XA_IID_ANDROIDBUFFERQUEUESOURCE` | [`media::openmax::Interface::AndroidBufferQueueSource`](crate::media::openmax::Interface::AndroidBufferQueueSource) | Identifier | An identifier alone does not provide an interface. |
//! | `XA_IID_ENGINE` | [`media::openmax::Interface::Engine`](crate::media::openmax::Interface::Engine) | Identifier | An identifier alone does not provide an interface. |
//! | `XA_IID_METADATAEXTRACTION` | [`media::openmax::Interface::MetadataExtraction`](crate::media::openmax::Interface::MetadataExtraction) | Identifier | An identifier alone does not provide an interface. |
//! | `XA_IID_OBJECT` | [`media::openmax::Interface::Object`](crate::media::openmax::Interface::Object) | Identifier | An identifier alone does not provide an interface. |
//! | `XA_IID_OUTPUTMIX` | [`media::openmax::Interface::OutputMix`](crate::media::openmax::Interface::OutputMix) | Identifier | An identifier alone does not provide an interface. |
//! | `XA_IID_PLAY` | [`media::openmax::Interface::Play`](crate::media::openmax::Interface::Play) | Identifier | An identifier alone does not provide an interface. |
//! | `XA_IID_PREFETCHSTATUS` | [`media::openmax::Interface::PrefetchStatus`](crate::media::openmax::Interface::PrefetchStatus) | Identifier | An identifier alone does not provide an interface. |
//! | `XA_IID_SEEK` | [`media::openmax::Interface::Seek`](crate::media::openmax::Interface::Seek) | Identifier | An identifier alone does not provide an interface. |
//! | `XA_IID_STREAMINFORMATION` | [`media::openmax::Interface::StreamInformation`](crate::media::openmax::Interface::StreamInformation) | Identifier | An identifier alone does not provide an interface. |
//! | `XA_IID_VOLUME` | [`media::openmax::Interface::Volume`](crate::media::openmax::Interface::Volume) | Identifier | An identifier alone does not provide an interface. |
//! | `slCreateEngine` | [`media::opensles::Engine::new`](crate::media::opensles::Engine::new) | Local | |
//! | `slQueryNumSupportedEngineInterfaces` | [`media::opensles::ENGINE_INTERFACES`](crate::media::opensles::ENGINE_INTERFACES) | Local | |
//! | `slQuerySupportedEngineInterfaces` | [`media::opensles::ENGINE_INTERFACES`](crate::media::opensles::ENGINE_INTERFACES) | Local | |
//! | `xaCreateEngine` | [`media::openmax::Object::create_engine`](crate::media::openmax::Object::create_engine) | Local | |
//! | `xaQueryNumSupportedEngineInterfaces` | [`media::openmax::ENGINE_INTERFACES`](crate::media::openmax::ENGINE_INTERFACES) | Local | |
//! | `xaQuerySupportedEngineInterfaces` | [`media::openmax::ENGINE_INTERFACES`](crate::media::openmax::ENGINE_INTERFACES) | Local | |
//!
//! ## Media formats, extractors and muxers
//!
//! The extractor reads PCM WAV and unfragmented MP4/3GP. Samples are indexed on the media timeline. The muxer takes a seekable writer. A ReadAt implementation owns callback data and supplies random access to a custom source.
//!
//! | Android name | Rust API | Boundary | Notes |
//! |---|---|---|---|
//! | `AMediaDataSource_close` | [`media::source::DataSource::close`](crate::media::source::DataSource::close) | Rust | |
//! | `AMediaDataSource_delete` | [`std::mem::drop`] | Ownership | |
//! | `AMediaDataSource_new` | [`media::source::DataSource::new`](crate::media::source::DataSource::new) | Rust | |
//! | `AMediaDataSource_setClose` | [`media::source::ReadAt::close`](crate::media::source::ReadAt::close) | Rust | |
//! | `AMediaDataSource_setGetAvailableSize` | [`media::source::ReadAt::available_size`](crate::media::source::ReadAt::available_size) | Rust | |
//! | `AMediaDataSource_setGetSize` | [`media::source::ReadAt::size`](crate::media::source::ReadAt::size) | Rust | |
//! | `AMediaDataSource_setReadAt` | [`media::source::ReadAt::read_at`](crate::media::source::ReadAt::read_at) | Rust | |
//! | `AMediaDataSource_setUserdata` | [`media::source::ReadAt`](crate::media::source::ReadAt) | Ownership | Store state in the implementation. |
//! | `AMediaExtractor_advance` | [`media::extractor::Extractor::advance`](crate::media::extractor::Extractor::advance) | Rust | |
//! | `AMediaExtractor_delete` | [`std::mem::drop`] | Ownership | |
//! | `AMediaExtractor_getCachedDuration` | [`media::extractor::Extractor::cached_duration_us`](crate::media::extractor::Extractor::cached_duration_us) | Rust | |
//! | `AMediaExtractor_getFileFormat` | [`media::extractor::Extractor::file_format`](crate::media::extractor::Extractor::file_format) | Rust | |
//! | `AMediaExtractor_getSampleFlags` | [`media::extractor::Sample.flags`](crate::media::extractor::Sample#structfield.flags) | Rust | |
//! | `AMediaExtractor_getSampleSize` | [`media::extractor::Sample.size`](crate::media::extractor::Sample#structfield.size) | Rust | |
//! | `AMediaExtractor_getSampleTime` | [`media::extractor::Sample.time_us`](crate::media::extractor::Sample#structfield.time_us) | Rust | |
//! | `AMediaExtractor_getSampleTrackIndex` | [`media::extractor::Sample.track`](crate::media::extractor::Sample#structfield.track) | Rust | |
//! | `AMediaExtractor_getTrackCount` | [`media::extractor::Extractor::track_count`](crate::media::extractor::Extractor::track_count) | Rust | |
//! | `AMediaExtractor_getTrackFormat` | [`media::extractor::Extractor::track_format`](crate::media::extractor::Extractor::track_format) | Rust | |
//! | `AMediaExtractor_new` | [`media::extractor::Extractor::new`](crate::media::extractor::Extractor::new) | Rust | |
//! | `AMediaExtractor_readSampleData` | [`media::extractor::Extractor::read_sample`](crate::media::extractor::Extractor::read_sample) | Rust | |
//! | `AMediaExtractor_seekTo` | [`media::extractor::Extractor::seek`](crate::media::extractor::Extractor::seek) | Rust | |
//! | `AMediaExtractor_selectTrack` | [`media::extractor::Extractor::select_track`](crate::media::extractor::Extractor::select_track) | Rust | |
//! | `AMediaExtractor_setDataSource` | [`media::extractor::Extractor::open`](crate::media::extractor::Extractor::open) | Rust | |
//! | `AMediaExtractor_setDataSourceCustom` | [`media::extractor::Extractor::new`](crate::media::extractor::Extractor::new) | Rust | |
//! | `AMediaExtractor_setDataSourceFd` | [`media::extractor::Extractor::from_reader`](crate::media::extractor::Extractor::from_reader) | Rust | |
//! | `AMediaExtractor_unselectTrack` | [`media::extractor::Extractor::select_track`](crate::media::extractor::Extractor::select_track) | Rust | |
//! | `AMediaFormat_clear` | [`media::format::MediaFormat::clear`](crate::media::format::MediaFormat::clear) | Rust | |
//! | `AMediaFormat_copy` | [`std::clone::Clone::clone`] | Ownership | |
//! | `AMediaFormat_delete` | [`std::mem::drop`] | Ownership | |
//! | `AMediaFormat_getBuffer` | [`media::format::MediaFormat::buffer`](crate::media::format::MediaFormat::buffer) | Rust | |
//! | `AMediaFormat_getDouble` | [`media::format::MediaFormat::double`](crate::media::format::MediaFormat::double) | Rust | |
//! | `AMediaFormat_getFloat` | [`media::format::MediaFormat::float`](crate::media::format::MediaFormat::float) | Rust | |
//! | `AMediaFormat_getInt32` | [`media::format::MediaFormat::i32`](crate::media::format::MediaFormat::i32) | Rust | |
//! | `AMediaFormat_getInt64` | [`media::format::MediaFormat::i64`](crate::media::format::MediaFormat::i64) | Rust | |
//! | `AMediaFormat_getRect` | [`media::format::MediaFormat::rect`](crate::media::format::MediaFormat::rect) | Rust | |
//! | `AMediaFormat_getSize` | [`media::format::MediaFormat::size`](crate::media::format::MediaFormat::size) | Rust | |
//! | `AMediaFormat_getString` | [`media::format::MediaFormat::string`](crate::media::format::MediaFormat::string) | Rust | |
//! | `AMediaFormat_new` | [`media::format::MediaFormat`](crate::media::format::MediaFormat) | Rust | |
//! | `AMediaFormat_setBuffer` | [`media::format::MediaFormat::set_buffer`](crate::media::format::MediaFormat::set_buffer) | Rust | |
//! | `AMediaFormat_setDouble` | [`media::format::MediaFormat::set_double`](crate::media::format::MediaFormat::set_double) | Rust | |
//! | `AMediaFormat_setFloat` | [`media::format::MediaFormat::set_float`](crate::media::format::MediaFormat::set_float) | Rust | |
//! | `AMediaFormat_setInt32` | [`media::format::MediaFormat::set_i32`](crate::media::format::MediaFormat::set_i32) | Rust | |
//! | `AMediaFormat_setInt64` | [`media::format::MediaFormat::set_i64`](crate::media::format::MediaFormat::set_i64) | Rust | |
//! | `AMediaFormat_setRect` | [`media::format::MediaFormat::set_rect`](crate::media::format::MediaFormat::set_rect) | Rust | |
//! | `AMediaFormat_setSize` | [`media::format::MediaFormat::set_size`](crate::media::format::MediaFormat::set_size) | Rust | |
//! | `AMediaFormat_setString` | [`media::format::MediaFormat::set_string`](crate::media::format::MediaFormat::set_string) | Rust | |
//! | `AMediaFormat_toString` | [`std::string::ToString::to_string`] | Rust | |
//! | `AMediaMuxer_addTrack` | [`media::mp4::Muxer::add_track`](crate::media::mp4::Muxer::add_track) | Rust | |
//! | `AMediaMuxer_delete` | [`media::mp4::Muxer::finish`](crate::media::mp4::Muxer::finish) | Ownership | Finish to finalize the file and recover the writer. |
//! | `AMediaMuxer_new` | [`media::mp4::Muxer::new`](crate::media::mp4::Muxer::new) | Rust | |
//! | `AMediaMuxer_setLocation` | [`media::mp4::Muxer::set_location`](crate::media::mp4::Muxer::set_location) | Rust | |
//! | `AMediaMuxer_setOrientationHint` | [`media::mp4::Muxer::set_orientation`](crate::media::mp4::Muxer::set_orientation) | Rust | |
//! | `AMediaMuxer_start` | [`media::mp4::Muxer::start`](crate::media::mp4::Muxer::start) | Rust | |
//! | `AMediaMuxer_stop` | [`media::mp4::Muxer::stop`](crate::media::mp4::Muxer::stop) | Rust | |
//! | `AMediaMuxer_writeSampleData` | [`media::mp4::Muxer::write_sample`](crate::media::mp4::Muxer::write_sample) | Rust | |
//!
//! ## Media codecs
//!
//! Software codecs handle individual PNG, JPEG and WebP frames. Unsupported codec types and encrypted inputs fail explicitly. Stream notifications use Rust channels. Rendering at a time tags the posted frame for scheduling by the host.
//!
//! | Android name | Rust API | Boundary | Notes |
//! |---|---|---|---|
//! | `AMediaCodec_configure` | [`media::codec::Codec::configure`](crate::media::codec::Codec::configure) | CPU | |
//! | `AMediaCodec_createCodecByName` | [`media::codec::Codec::by_name`](crate::media::codec::Codec::by_name) | CPU | |
//! | `AMediaCodec_createDecoderByType` | [`media::codec::Codec::decoder`](crate::media::codec::Codec::decoder) | CPU | |
//! | `AMediaCodec_createEncoderByType` | [`media::codec::Codec::encoder`](crate::media::codec::Codec::encoder) | CPU | |
//! | `AMediaCodec_createInputSurface` | [`media::codec::Codec::create_input_surface`](crate::media::codec::Codec::create_input_surface) | CPU | |
//! | `AMediaCodec_createPersistentInputSurface` | [`media::codec::Codec::persistent_input_surface`](crate::media::codec::Codec::persistent_input_surface) | CPU | A reusable Rust window with one encoder at a time. |
//! | `AMediaCodec_delete` | [`std::mem::drop`] | Ownership | |
//! | `AMediaCodec_dequeueInputBuffer` | [`media::codec::Codec::dequeue_input`](crate::media::codec::Codec::dequeue_input) | CPU | |
//! | `AMediaCodec_dequeueOutputBuffer` | [`media::codec::Codec::dequeue_output`](crate::media::codec::Codec::dequeue_output) | CPU | |
//! | `AMediaCodec_flush` | [`media::codec::Codec::flush`](crate::media::codec::Codec::flush) | CPU | |
//! | `AMediaCodec_getInputBuffer` | [`media::codec::Codec::input_buffer`](crate::media::codec::Codec::input_buffer) | CPU | |
//! | `AMediaCodec_getInputFormat` | [`media::codec::Codec::input_format`](crate::media::codec::Codec::input_format) | CPU | |
//! | `AMediaCodec_getName` | [`media::codec::Codec::name`](crate::media::codec::Codec::name) | CPU | |
//! | `AMediaCodec_getOutputBuffer` | [`media::codec::Codec::output_buffer`](crate::media::codec::Codec::output_buffer) | CPU | |
//! | `AMediaCodec_getOutputFormat` | [`media::codec::Codec::output_format`](crate::media::codec::Codec::output_format) | CPU | |
//! | `AMediaCodec_queueInputBuffer` | [`media::codec::Codec::queue_input`](crate::media::codec::Codec::queue_input) | CPU | |
//! | `AMediaCodec_queueSecureInputBuffer` | [`media::codec::Codec::queue_secure_input`](crate::media::codec::Codec::queue_secure_input) | Limited | Only clear subsamples. |
//! | `AMediaCodec_releaseName` | [`media::codec::Codec::name`](crate::media::codec::Codec::name) | Ownership | End the string borrow. |
//! | `AMediaCodec_releaseOutputBuffer` | [`media::codec::Codec::release_output`](crate::media::codec::Codec::release_output) | CPU | |
//! | `AMediaCodec_releaseOutputBufferAtTime` | [`media::codec::Codec::release_output`](crate::media::codec::Codec::release_output) | CPU | |
//! | `AMediaCodec_setAsyncNotifyCallback` | [`media::codec::Codec::set_notifications`](crate::media::codec::Codec::set_notifications) | CPU | |
//! | `AMediaCodec_setInputSurface` | [`media::codec::Codec::set_input_surface`](crate::media::codec::Codec::set_input_surface) | CPU | |
//! | `AMediaCodec_setOutputSurface` | [`media::codec::Codec::set_output_surface`](crate::media::codec::Codec::set_output_surface) | CPU | |
//! | `AMediaCodec_setParameters` | [`media::codec::Codec::set_parameters`](crate::media::codec::Codec::set_parameters) | CPU | |
//! | `AMediaCodec_signalEndOfInputStream` | [`media::codec::Codec::signal_end_of_input`](crate::media::codec::Codec::signal_end_of_input) | CPU | |
//! | `AMediaCodec_start` | [`media::codec::Codec::start`](crate::media::codec::Codec::start) | CPU | |
//! | `AMediaCodec_stop` | [`media::codec::Codec::stop`](crate::media::codec::Codec::stop) | CPU | |
//!
//! ## Media crypto and DRM
//!
//! CryptoInfo stores subsample metadata and clears sensitive fields on drop. NoProvider reports unsupported. A host must supply its own Rust provider for protected media. The Drm trait describes the interface only.
//!
//! | Android name | Rust API | Boundary | Notes |
//! |---|---|---|---|
//! | `AMediaCodecCryptoInfo_delete` | [`std::mem::drop`] | Ownership | |
//! | `AMediaCodecCryptoInfo_getClearBytes` | [`media::crypto::CryptoInfo::clear_bytes`](crate::media::crypto::CryptoInfo::clear_bytes) | Rust | |
//! | `AMediaCodecCryptoInfo_getEncryptedBytes` | [`media::crypto::CryptoInfo::encrypted_bytes`](crate::media::crypto::CryptoInfo::encrypted_bytes) | Rust | |
//! | `AMediaCodecCryptoInfo_getIV` | [`media::crypto::CryptoInfo::iv`](crate::media::crypto::CryptoInfo::iv) | Rust | |
//! | `AMediaCodecCryptoInfo_getKey` | [`media::crypto::CryptoInfo::key`](crate::media::crypto::CryptoInfo::key) | Rust | |
//! | `AMediaCodecCryptoInfo_getMode` | [`media::crypto::CryptoInfo::mode`](crate::media::crypto::CryptoInfo::mode) | Rust | |
//! | `AMediaCodecCryptoInfo_getNumSubSamples` | [`media::crypto::CryptoInfo::subsamples`](crate::media::crypto::CryptoInfo::subsamples) | Rust | |
//! | `AMediaCodecCryptoInfo_new` | [`media::crypto::CryptoInfo::new`](crate::media::crypto::CryptoInfo::new) | Rust | |
//! | `AMediaCodecCryptoInfo_setPattern` | [`media::crypto::CryptoInfo.pattern`](crate::media::crypto::CryptoInfo#structfield.pattern) | Rust | |
//! | `AMediaCrypto_delete` | [`std::mem::drop`] | Ownership | |
//! | `AMediaCrypto_isCryptoSchemeSupported` | [`media::crypto::Provider::supports`](crate::media::crypto::Provider::supports) | Provider | |
//! | `AMediaCrypto_new` | [`media::crypto::Provider::create_crypto`](crate::media::crypto::Provider::create_crypto) | Provider | |
//! | `AMediaCrypto_requiresSecureDecoderComponent` | [`media::crypto::MediaCrypto::requires_secure_decoder`](crate::media::crypto::MediaCrypto::requires_secure_decoder) | Provider | |
//! | `AMediaDrm_closeSession` | [`media::crypto::Drm::close_session`](crate::media::crypto::Drm::close_session) | Provider | |
//! | `AMediaDrm_createByUUID` | [`media::crypto::Provider::create_drm`](crate::media::crypto::Provider::create_drm) | Provider | |
//! | `AMediaDrm_getKeyRequest` | [`media::crypto::Drm::key_request`](crate::media::crypto::Drm::key_request) | Provider | |
//! | `AMediaDrm_getProvisionRequest` | [`media::crypto::Drm::provision_request`](crate::media::crypto::Drm::provision_request) | Provider | |
//! | `AMediaDrm_isCryptoSchemeSupported` | [`media::crypto::Provider::supports`](crate::media::crypto::Provider::supports) | Provider | |
//! | `AMediaDrm_openSession` | [`media::crypto::Drm::open_session`](crate::media::crypto::Drm::open_session) | Provider | |
//! | `AMediaDrm_provideKeyResponse` | [`media::crypto::Drm::provide_key_response`](crate::media::crypto::Drm::provide_key_response) | Provider | |
//! | `AMediaDrm_provideProvisionResponse` | [`media::crypto::Drm::provide_provision_response`](crate::media::crypto::Drm::provide_provision_response) | Provider | |
//! | `AMediaDrm_release` | [`std::mem::drop`] | Ownership | |
//! | `AMediaDrm_setOnEventListener` | [`media::crypto::Drm::set_listener`](crate::media::crypto::Drm::set_listener) | Provider | |
//! | `AMediaDrm_setPropertyByteArray` | [`media::crypto::Drm::set_property_bytes`](crate::media::crypto::Drm::set_property_bytes) | Provider | |
//! | `AMediaDrm_setPropertyString` | [`media::crypto::Drm::set_property_string`](crate::media::crypto::Drm::set_property_string) | Provider | |
//!
//! ## Event loop, sensors, fonts, memory and tracing
//!
//! A Source registration replaces an OS descriptor. The host signals readiness and dropping the source removes the registration. Sensor queues require explicitly supplied readings. Tracing defaults to disabled. Shared memory stays within this process.
//!
//! | Android name | Rust API | Boundary | Notes |
//! |---|---|---|---|
//! | `AChoreographer_getInstance` | [`looper::Choreographer::for_thread`](crate::looper::Choreographer::for_thread) | Local | Requires a prepared looper. |
//! | `AChoreographer_postFrameCallback` | [`looper::Choreographer::post_frame`](crate::looper::Choreographer::post_frame) | Local | |
//! | `AChoreographer_postFrameCallback64` | [`looper::Choreographer::post_frame`](crate::looper::Choreographer::post_frame) | Local | |
//! | `AChoreographer_postFrameCallbackDelayed` | [`looper::Choreographer::post_frame`](crate::looper::Choreographer::post_frame) | Local | |
//! | `AChoreographer_postFrameCallbackDelayed64` | [`looper::Choreographer::post_frame`](crate::looper::Choreographer::post_frame) | Local | |
//! | `AFont_close` | [`std::mem::drop`] | Ownership | |
//! | `AFont_getAxisCount` | [`font::Font.axes`](crate::font::Font#structfield.axes) | Rust | |
//! | `AFont_getAxisTag` | [`font::Axis.tag`](crate::font::Axis#structfield.tag) | Rust | |
//! | `AFont_getAxisValue` | [`font::Axis.value`](crate::font::Axis#structfield.value) | Rust | |
//! | `AFont_getCollectionIndex` | [`font::Font.collection_index`](crate::font::Font#structfield.collection_index) | Rust | |
//! | `AFont_getFontFilePath` | [`font::Font.path`](crate::font::Font#structfield.path) | Rust | |
//! | `AFont_getLocale` | [`font::Font.locale`](crate::font::Font#structfield.locale) | Limited | Empty when not supplied. |
//! | `AFont_getWeight` | [`font::Font.weight`](crate::font::Font#structfield.weight) | Rust | |
//! | `AFont_isItalic` | [`font::Font.italic`](crate::font::Font#structfield.italic) | Rust | |
//! | `ALooper_acquire` | [`std::clone::Clone::clone`] | Ownership | |
//! | `ALooper_addFd` | [`looper::Looper::register`](crate::looper::Looper::register) | Local | |
//! | `ALooper_forThread` | [`looper::Looper::for_thread`](crate::looper::Looper::for_thread) | Local | |
//! | `ALooper_pollAll` | [`looper::Looper::poll_all`](crate::looper::Looper::poll_all) | Local | |
//! | `ALooper_pollOnce` | [`looper::Looper::poll_once`](crate::looper::Looper::poll_once) | Local | |
//! | `ALooper_prepare` | [`looper::Looper::prepare`](crate::looper::Looper::prepare) | Local | |
//! | `ALooper_release` | [`std::mem::drop`] | Ownership | |
//! | `ALooper_removeFd` | [`std::mem::drop`] | Ownership | |
//! | `ALooper_wake` | [`looper::Looper::wake`](crate::looper::Looper::wake) | Local | |
//! | `ASensorEventQueue_disableSensor` | [`sensor::EventQueue::disable`](crate::sensor::EventQueue::disable) | Local | |
//! | `ASensorEventQueue_enableSensor` | [`sensor::EventQueue::enable`](crate::sensor::EventQueue::enable) | Local | |
//! | `ASensorEventQueue_getEvents` | [`sensor::EventQueue::events`](crate::sensor::EventQueue::events) | Local | |
//! | `ASensorEventQueue_hasEvents` | [`sensor::EventQueue::has_events`](crate::sensor::EventQueue::has_events) | Local | |
//! | `ASensorEventQueue_setEventRate` | [`sensor::EventQueue::set_rate`](crate::sensor::EventQueue::set_rate) | Local | |
//! | `ASensorManager_createEventQueue` | [`sensor::Manager::create_queue`](crate::sensor::Manager::create_queue) | Local | |
//! | `ASensorManager_destroyEventQueue` | [`std::mem::drop`] | Ownership | |
//! | `ASensorManager_getDefaultSensor` | [`sensor::Manager::default_sensor`](crate::sensor::Manager::default_sensor) | Local | |
//! | `ASensorManager_getDefaultSensorEx` | [`sensor::Manager::default_sensor`](crate::sensor::Manager::default_sensor) | Local | |
//! | `ASensorManager_getInstance` | [`sensor::Manager::system`](crate::sensor::Manager::system) | Local | |
//! | `ASensorManager_getInstanceForPackage` | [`sensor::Manager::system`](crate::sensor::Manager::system) | Local | |
//! | `ASensorManager_getSensorList` | [`sensor::Manager::sensors`](crate::sensor::Manager::sensors) | Local | |
//! | `ASensor_getMinDelay` | [`sensor::Sensor.min_delay`](crate::sensor::Sensor#structfield.min_delay) | Rust | |
//! | `ASensor_getName` | [`sensor::Sensor.name`](crate::sensor::Sensor#structfield.name) | Rust | |
//! | `ASensor_getResolution` | [`sensor::Sensor.resolution`](crate::sensor::Sensor#structfield.resolution) | Rust | |
//! | `ASensor_getType` | [`sensor::Sensor.kind`](crate::sensor::Sensor#structfield.kind) | Rust | |
//! | `ASensor_getVendor` | [`sensor::Sensor.vendor`](crate::sensor::Sensor#structfield.vendor) | Rust | |
//! | `ASharedMemory_create` | [`shared_memory::SharedMemory::new`](crate::shared_memory::SharedMemory::new) | Local | |
//! | `ASharedMemory_getSize` | [`shared_memory::SharedMemory::size`](crate::shared_memory::SharedMemory::size) | Local | |
//! | `ASharedMemory_setProt` | [`shared_memory::SharedMemory::restrict`](crate::shared_memory::SharedMemory::restrict) | Local | |
//! | `ASystemFontIterator_close` | [`std::mem::drop`] | Ownership | |
//! | `ASystemFontIterator_next` | [`std::iter::Iterator::next`] | Rust | |
//! | `ASystemFontIterator_open` | [`font::FontIterator::open`](crate::font::FontIterator::open) | Rust | |
//! | `ATrace_beginAsyncSection` | [`trace::Trace::begin_async`](crate::trace::Trace::begin_async) | Local | |
//! | `ATrace_beginSection` | [`trace::Trace::section`](crate::trace::Trace::section) | Local | |
//! | `ATrace_endAsyncSection` | [`trace::Trace::end_async`](crate::trace::Trace::end_async) | Local | |
//! | `ATrace_endSection` | [`std::mem::drop`] | Ownership | |
//! | `ATrace_isEnabled` | [`trace::Trace::enabled`](crate::trace::Trace::enabled) | Local | |
//! | `ATrace_setCounter` | [`trace::Trace::counter`](crate::trace::Trace::counter) | Local | |
//!
//! ## Unicode properties and text
//!
//! The backend uses ICU4X with compiled Unicode data. Its version identifies ICU4X. Characters are Unicode scalar values. UTF-16 indices count code units. Conversions reject invalid input.
//!
//! | Android name | Rust API | Boundary | Notes |
//! |---|---|---|---|
//! | `u_charDirection` | [`icu::characters::direction`](shiraz_icu::characters::direction) | Rust | |
//! | `u_charType` | [`icu::characters::category`](shiraz_icu::characters::category) | Rust | |
//! | `u_errorName` | [`icu::error_name`](shiraz_icu::error_name) | Rust | |
//! | `u_foldCase` | [`icu::characters::fold`](shiraz_icu::characters::fold) | Rust | |
//! | `u_getIntPropertyValue` | [`icu::characters::integer_property`](shiraz_icu::characters::integer_property) | Rust | |
//! | `u_getUnicodeVersion` | [`icu::UNICODE_VERSION`](shiraz_icu::UNICODE_VERSION) | Rust | |
//! | `u_getVersion` | [`icu::VERSION`](shiraz_icu::VERSION) | Limited | ICU4X release. |
//! | `u_hasBinaryProperty` | [`icu::characters::has_property`](shiraz_icu::characters::has_property) | Rust | |
//! | `u_isUWhiteSpace` | [`icu::characters::is_unicode_whitespace`](shiraz_icu::characters::is_unicode_whitespace) | Rust | |
//! | `u_isWhitespace` | [`icu::characters::is_whitespace`](shiraz_icu::characters::is_whitespace) | Rust | |
//! | `u_isalnum` | [`icu::characters::is_alphanumeric`](shiraz_icu::characters::is_alphanumeric) | Rust | |
//! | `u_isalpha` | [`icu::characters::is_alpha`](shiraz_icu::characters::is_alpha) | Rust | |
//! | `u_isdefined` | [`icu::characters::is_defined`](shiraz_icu::characters::is_defined) | Rust | |
//! | `u_isdigit` | [`icu::characters::is_digit`](shiraz_icu::characters::is_digit) | Rust | |
//! | `u_isspace` | [`icu::characters::is_space`](shiraz_icu::characters::is_space) | Rust | |
//! | `u_strCaseCompare` | [`icu::text::compare_ignore_case`](shiraz_icu::text::compare_ignore_case) | Rust | |
//! | `u_strFoldCase` | [`icu::text::fold`](shiraz_icu::text::fold) | Rust | |
//! | `u_strFromUTF8` | [`icu::text::from_utf8`](shiraz_icu::text::from_utf8) | Rust | |
//! | `u_strToLower` | [`icu::locale::Locale::lower`](shiraz_icu::locale::Locale::lower) | Rust | |
//! | `u_strToUTF8` | [`icu::text::to_utf8`](shiraz_icu::text::to_utf8) | Rust | |
//! | `u_strToUpper` | [`icu::locale::Locale::upper`](shiraz_icu::locale::Locale::upper) | Rust | |
//! | `u_strcmp` | [`icu::text::compare`](shiraz_icu::text::compare) | Rust | |
//! | `u_strlen` | [`icu::text::terminated_length`](shiraz_icu::text::terminated_length) | Rust | |
//! | `u_tolower` | [`icu::characters::lower`](shiraz_icu::characters::lower) | Rust | |
//! | `u_totitle` | [`icu::characters::title`](shiraz_icu::characters::title) | Rust | |
//! | `u_toupper` | [`icu::characters::upper`](shiraz_icu::characters::upper) | Rust | |
//! | `ubidi_close` | [`std::mem::drop`] | Ownership | |
//! | `ubidi_countRuns` | [`icu::boundary::Bidi.visual_runs`](shiraz_icu::boundary::Bidi#structfield.visual_runs) | Rust | |
//! | `ubidi_getDirection` | [`icu::boundary::Bidi.direction`](shiraz_icu::boundary::Bidi#structfield.direction) | Rust | |
//! | `ubidi_getParaLevel` | [`icu::boundary::Bidi.paragraph_level`](shiraz_icu::boundary::Bidi#structfield.paragraph_level) | Rust | |
//! | `ubidi_getVisualRun` | [`icu::boundary::Bidi.visual_runs`](shiraz_icu::boundary::Bidi#structfield.visual_runs) | Rust | |
//! | `ubidi_open` | [`icu::boundary::Bidi::paragraph`](shiraz_icu::boundary::Bidi::paragraph) | Rust | |
//! | `ubidi_setPara` | [`icu::boundary::Bidi::paragraph`](shiraz_icu::boundary::Bidi::paragraph) | Rust | |
//! | `ubrk_close` | [`std::mem::drop`] | Ownership | |
//! | `ubrk_current` | [`icu::boundary::Breaks::current`](shiraz_icu::boundary::Breaks::current) | Rust | |
//! | `ubrk_first` | [`icu::boundary::Breaks::first`](shiraz_icu::boundary::Breaks::first) | Rust | |
//! | `ubrk_following` | [`icu::boundary::Breaks::following`](shiraz_icu::boundary::Breaks::following) | Rust | |
//! | `ubrk_last` | [`icu::boundary::Breaks::last`](shiraz_icu::boundary::Breaks::last) | Rust | |
//! | `ubrk_next` | [`icu::boundary::Breaks::advance`](shiraz_icu::boundary::Breaks::advance) | Rust | |
//! | `ubrk_open` | [`icu::boundary::Breaks::new`](shiraz_icu::boundary::Breaks::new) | Rust | |
//! | `ubrk_preceding` | [`icu::boundary::Breaks::preceding`](shiraz_icu::boundary::Breaks::preceding) | Rust | |
//! | `ubrk_previous` | [`icu::boundary::Breaks::previous`](shiraz_icu::boundary::Breaks::previous) | Rust | |
//! | `ubrk_setText` | [`icu::boundary::Breaks::set_text`](shiraz_icu::boundary::Breaks::set_text) | Rust | |
//! | `ucnv_close` | [`std::mem::drop`] | Ownership | |
//! | `ucnv_fromUChars` | [`icu::text::Converter::encode`](shiraz_icu::text::Converter::encode) | Limited | |
//! | `ucnv_getName` | [`icu::text::Converter::name`](shiraz_icu::text::Converter::name) | Limited | |
//! | `ucnv_open` | [`icu::text::Converter::new`](shiraz_icu::text::Converter::new) | Limited | |
//! | `ucnv_toUChars` | [`icu::text::Converter::decode`](shiraz_icu::text::Converter::decode) | Limited | |
//! | `unorm2_getNFCInstance` | [`icu::text::Normalization::Nfc`](shiraz_icu::text::Normalization::Nfc) | Rust | |
//! | `unorm2_getNFDInstance` | [`icu::text::Normalization::Nfd`](shiraz_icu::text::Normalization::Nfd) | Rust | |
//! | `unorm2_getNFKCInstance` | [`icu::text::Normalization::Nfkc`](shiraz_icu::text::Normalization::Nfkc) | Rust | |
//! | `unorm2_getNFKDInstance` | [`icu::text::Normalization::Nfkd`](shiraz_icu::text::Normalization::Nfkd) | Rust | |
//! | `unorm2_isNormalized` | [`icu::text::Normalization::is_normalized`](shiraz_icu::text::Normalization::is_normalized) | Rust | |
//! | `unorm2_normalize` | [`icu::text::Normalization::normalize`](shiraz_icu::text::Normalization::normalize) | Rust | |
//! | `uscript_getScript` | [`icu::characters::script`](shiraz_icu::characters::script) | Rust | |
//! | `uscript_getShortName` | [`icu::characters::script_name`](shiraz_icu::characters::script_name) | Rust | |
//! | `utext_close` | [`std::mem::drop`] | Ownership | |
//! | `utext_openUChars` | [`icu::text::Text::from_utf16`](shiraz_icu::text::Text::from_utf16) | Rust | |
//! | `utext_openUTF8` | [`icu::text::Text::from_utf8`](shiraz_icu::text::Text::from_utf8) | Rust | |
//! | `utrans_close` | [`std::mem::drop`] | Ownership | |
//! | `utrans_openU` | [`icu::transliteration::Transliterator::new`](shiraz_icu::transliteration::Transliterator::new) | Limited | |
//! | `utrans_transUChars` | [`icu::transliteration::Transliterator::replace`](shiraz_icu::transliteration::Transliterator::replace) | Limited | |
//!
//! ## Locales, sorting, numbers and dates
//!
//! Locale accepts BCP-47 tags and underscore-separated identifiers. Collation uses typed attributes. Decimal style and Gregorian date patterns use compiled locale data. The Rust host supplies the named time zone. Invalid or ambiguous wall times fail.
//!
//! | Android name | Rust API | Boundary | Notes |
//! |---|---|---|---|
//! | `ucal_close` | [`std::mem::drop`] | Ownership | |
//! | `ucal_get` | [`icu::calendar::Calendar::get`](shiraz_icu::calendar::Calendar::get) | Limited | |
//! | `ucal_getNow` | [`icu::calendar::now_ms`](shiraz_icu::calendar::now_ms) | Limited | |
//! | `ucal_open` | [`icu::calendar::Calendar::new`](shiraz_icu::calendar::Calendar::new) | Limited | |
//! | `ucal_set` | [`icu::calendar::Calendar::set`](shiraz_icu::calendar::Calendar::set) | Limited | |
//! | `ucol_close` | [`std::mem::drop`] | Ownership | |
//! | `ucol_getAttribute` | [`icu::collation::Collator::attributes`](shiraz_icu::collation::Collator::attributes) | Rust | |
//! | `ucol_getStrength` | [`icu::collation::Collator::attributes`](shiraz_icu::collation::Collator::attributes) | Rust | |
//! | `ucol_open` | [`icu::collation::Collator::new`](shiraz_icu::collation::Collator::new) | Rust | |
//! | `ucol_setAttribute` | [`icu::collation::Collator::set`](shiraz_icu::collation::Collator::set) | Rust | |
//! | `ucol_setStrength` | [`icu::collation::Collator::set`](shiraz_icu::collation::Collator::set) | Rust | |
//! | `ucol_strcoll` | [`icu::collation::Collator::compare_utf16`](shiraz_icu::collation::Collator::compare_utf16) | Rust | |
//! | `ucol_strcollUTF8` | [`icu::collation::Collator::compare`](shiraz_icu::collation::Collator::compare) | Rust | |
//! | `udat_close` | [`std::mem::drop`] | Ownership | |
//! | `udat_format` | [`icu::date::DateFormat::format`](shiraz_icu::date::DateFormat::format) | Limited | |
//! | `udat_open` | [`icu::date::DateFormat::new`](shiraz_icu::date::DateFormat::new) | Limited | |
//! | `udat_parse` | [`icu::date::DateFormat::parse`](shiraz_icu::date::DateFormat::parse) | Limited | |
//! | `uloc_canonicalize` | [`icu::locale::Locale::canonical_name`](shiraz_icu::locale::Locale::canonical_name) | Rust | |
//! | `uloc_forLanguageTag` | [`icu::locale::Locale`](shiraz_icu::locale::Locale) | Rust | Parse with FromStr. |
//! | `uloc_getCountry` | [`icu::locale::Locale::region`](shiraz_icu::locale::Locale::region) | Rust | |
//! | `uloc_getDefault` | [`icu::locale::Locale`](shiraz_icu::locale::Locale) | Rust | Construct with Default. |
//! | `uloc_getLanguage` | [`icu::locale::Locale::language`](shiraz_icu::locale::Locale::language) | Rust | |
//! | `uloc_getScript` | [`icu::locale::Locale::script`](shiraz_icu::locale::Locale::script) | Rust | |
//! | `uloc_toLanguageTag` | [`icu::locale::Locale::language_tag`](shiraz_icu::locale::Locale::language_tag) | Rust | |
//! | `unum_close` | [`std::mem::drop`] | Ownership | |
//! | `unum_formatDouble` | [`icu::number::NumberFormat::format_double`](shiraz_icu::number::NumberFormat::format_double) | Limited | |
//! | `unum_formatInt64` | [`icu::number::NumberFormat::format_integer`](shiraz_icu::number::NumberFormat::format_integer) | Limited | |
//! | `unum_open` | [`icu::number::NumberFormat::new`](shiraz_icu::number::NumberFormat::new) | Limited | |
//! | `unum_parseDouble` | [`icu::number::NumberFormat::parse`](shiraz_icu::number::NumberFormat::parse) | Limited | |
