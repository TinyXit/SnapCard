# Third-party notices

SnapCard's original source code is licensed under GPL-3.0-only (see `LICENSE`). The following components are separate third-party works and remain under their own licenses. This notice does not replace those licenses.

| Component | Usage in SnapCard | License / upstream |
| --- | --- | --- |
| Rust crates listed in `src-tauri/Cargo.lock` | Tauri, serde, reqwest, image/webp, ONNX Runtime binding, OpenCV-free QR/bar scanning, ECDSA verification, UI, and other libraries | Each crate's own license; exact versions and sources are locked in `Cargo.lock` and can be inspected with `cargo metadata` |
| `ort` / ONNX Runtime | Local OCR inference; `DirectML.dll` is the GPU execution provider library bundled beside the executable | ONNX Runtime and Microsoft DirectML retain their own licenses and redistribution terms |
| PP-OCRv6 small detection and recognition models / dictionary in `src-tauri/models/` | Embedded local Chinese/English OCR | RapidOCR / PaddleOCR / PaddlePaddle upstream model and tool licenses; the model names and provenance are retained in the source tree |
| `rapidocr-core` and its OCR model runtime | Local OCR decoding and inference | Upstream crate and model licenses |
| WebView2 Runtime | UI rendering; installer uses the official bootstrapper when runtime is absent | Microsoft Software License Terms for WebView2 |
| MyMemory Translation API | Optional translation only when requested by the user | MyMemory service terms and quota/privacy policy |
| BumpAPI | Version check, release metadata and download URL discovery | BumpAPI service; update responses are verified with the ECDSA P-256 public key embedded in `src-tauri/src/updater.rs` |

Distribution of an installer or executable does not imply endorsement by any third-party project or trademark holder. For authoritative license terms, consult the exact source distribution and license files of the pinned upstream dependency versions.
