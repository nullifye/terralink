# Product Requirements Document (PRD): Off-Grid P2P Emergency & Local Communication App

## 1. Document Control & Overview
* **Project Name:** Project TerraLink
* **Target Platforms:** Android (API 26+), macOS (12.0+)
* **Core Objective:** Provide ultra-lightweight, zero-internet, peer-to-peer (P2P) text messaging and full-duplex/PTT voice calling over local wireless interfaces (Wi-Fi Direct, Local Hotspot, LAN, and BLE).
* **Primary Constraint:** Extreme resource efficiency (Target: < 25 MB RAM idle, < 45 MB RAM active voice call, near-0% idle CPU utilization) using a shared **Rust Core Engine** paired with **100% Native Platform UIs** (Kotlin/Android & Swift/macOS).

## 2. System Architecture & Tech Stack
* **Shared Core (`core-rust`):** Written in Rust, compiled as `.so` (Android) and `.dylib` (macOS). Handles device discovery, transport sockets, mesh routing, Opus encoding/decoding, Noise encryption, and SQLite persistence.
* **FFI Bridge:** **Mozilla UniFFI** to auto-generate type-safe Kotlin and Swift bindings without manual JNI boilerplate.
* **Android Client:** **Kotlin** + **Jetpack Compose** + **AAudio** (native C/C++ low-latency audio) + **BLE Fallback**.
* **macOS Client:** **Swift** + **SwiftUI** + **AVAudioEngine / CoreAudio** + **CoreBluetooth BLE Fallback**.

## 3. Core Functional Requirements
* **Zero-Config Discovery:** UDP Multicast (`239.255.44.60:44600`) + connectionless BLE advertising/scanning fallback.
* **Offline Text Messaging & Mesh Relay:** Length-prefixed MessagePack over TCP with `TTL = 5` hop store-and-forward routing and bounded 512-entry LRU deduplication.
* **Low-Latency Voice Call (VoIP):** 16 kHz, 16-bit mono PCM (20ms frames = 640 bytes) encoded with `libopus` (16 kbps VoIP + FEC), buffered in lock-free ring buffers (`100ms` jitter buffer), and transmitted over UDP. Supports full-duplex and Push-To-Talk (PTT).
* **End-to-End Encryption:** `Noise_XX_25519_ChaChaPoly_BLAKE2s` via `snow` crate for 1-to-1 chat and stateless nonce-prefixed UDP voice frames.
* **Local Persistence:** SQLite in WAL mode with `cache_size = -1024` (1 MB max page cache).

## 4. Performance Targets
* **Idle RAM Usage:** < 25 MB
* **Active Call RAM:** < 45 MB
* **Idle CPU Usage:** < 0.5%
* **Audio Latency:** < 120 ms glass-to-glass
* **Binary Size:** < 8 MB (`opt-level = "z"`, LTO enabled, stripped symbols)
