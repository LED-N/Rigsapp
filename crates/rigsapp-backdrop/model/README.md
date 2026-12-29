# The person cut-out

`person.bin` is MediaPipe's *Selfie Segmentation* network, landscape version (144 × 256), by Google, under the [Apache License 2.0](https://github.com/google-ai-edge/mediapipe/blob/master/LICENSE) (the license text goes into every distribution through `scripts/notices.js`).

Changed by Rigsapp: only the container. `scripts/person_model.py` takes the weights out of the [published file](https://storage.googleapis.com/mediapipe-models/image_segmenter/selfie_segmenter_landscape/float16/latest/selfie_segmenter_landscape.tflite) as they are, and `src/network.rs` runs them.
