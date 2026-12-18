# Third-party sources

This crate was written for TerraLink. It follows Google's Quick Share protocol, using these sources:

- **google/nearby** (https://github.com/google/nearby), Copyright 2020-2023 Google LLC, Apache License 2.0.
  The message definitions in `src/proto.rs` are adapted from `offline_wire_formats.proto` and `wire_format.proto`:
  rewritten by hand in Rust, with unused messages and fields left out. `src/ble.rs` and `src/network.rs` follow the
  Bluetooth formats and the change to a faster network in `connections/implementation`. `src/gatt.rs` follows the
  packet format in `internal/weave`. The Bluetooth GATT code in TerraLink's Windows app
  (`windows/src-tauri/src/quick_share_ble.rs`) and Android app (`QuickShareGatt.kt`) follows the same service and
  characteristic layout, and the Windows app follows the approach of `internal/platform/implementation/windows`. No code
  was copied.
- **google/ukey2** (https://github.com/google/ukey2), Copyright 2020 Google LLC, Apache License 2.0.
  The key exchange messages in `src/proto.rs` are adapted in the same way from `ukey.proto`, `securemessage.proto`,
  `securegcm.proto` and `device_to_device_messages.proto`. `src/ukey.rs` and `src/secure.rs` follow its description of
  the key exchange.
- **NearDrop** (https://github.com/grishka/NearDrop), released into the public domain (Unlicense). Its description of the
  protocol was used as a reference.
- **Chromium** (https://chromium.googlesource.com/chromium/src), Copyright 2020 The Chromium Authors, BSD 3-Clause
  License. `fast_initiation_advertiser.cc` was used as a reference for the format of the Bluetooth signal in TerraLink's
  Android app (`QuickShareNet.kt`). No code was copied.

The Apache License 2.0 is in `LICENSE-APACHE`. Quick Share and Android are trademarks of Google LLC. This project is not
affiliated with or endorsed by Google.
