# The voice isolation

`voice.bin` is the network of *DeepFilterNet 3*, by Hendrik Schröter, under the [MIT License](https://github.com/Rikorose/DeepFilterNet/blob/main/LICENSE-MIT) or the [Apache License 2.0](https://github.com/Rikorose/DeepFilterNet/blob/main/LICENSE-APACHE) (the text of the latter goes into every distribution through `scripts/notices.js`).

Changed by Rigsapp: `scripts/voice_model.py` takes the weights out of the [published file](https://github.com/Rikorose/DeepFilterNet/blob/main/models/DeepFilterNet3_onnx.tar.gz) (SHA-256 `c94d91f70911001c946e0fabb4aa9adc37045f45a03b56008cb0c8244cb63616`), as 16-bit floats, and as 8-bit whole numbers for the large matrices of its recurrent layers. `src/dsp/isolate/network.rs` runs them, with none of the project's code.
