"""Convert the DeepFilterNet 3 network for rigsapp-audio.

    python scripts/voice_model.py DeepFilterNet3_onnx.tar.gz crates/rigsapp-audio/model/voice.bin

Input: https://github.com/Rikorose/DeepFilterNet/blob/main/models/DeepFilterNet3_onnx.tar.gz
(Hendrik Schröter, MIT or Apache License 2.0, see crates/rigsapp-audio/model/README.md).
Needs the Python packages "onnx" and "numpy".

The network is always the same, so the file is only its weights, in the order in which
`Weights::read` (src/dsp/isolate/network.rs) takes them: 16-bit floats, little-endian, by input
then output; but for the matrices of the GRUs, 8-bit whole numbers with a scale (16-bit float) per
output, in blocks of 64 outputs, then pairs of inputs, then outputs.
"""
import io
import sys
import tarfile

import numpy as np
import onnx
from onnx import numpy_helper

out = []


def floats(values):
    data = np.ascontiguousarray(values, dtype="<f2")
    assert np.isfinite(data).all()
    out.append(data.tobytes())


def pad(values, size):
    room = np.zeros((*values.shape[:-1], size - values.shape[-1]), values.dtype)
    return np.concatenate([values, room], -1)


class Graph:
    def __init__(self, archive, name):
        member = next(m for m in archive.getmembers() if m.name.endswith(name + ".onnx"))
        graph = onnx.load(io.BytesIO(archive.extractfile(member).read())).graph
        self.nodes = list(graph.node)
        self.values = {i.name: numpy_helper.to_array(i) for i in graph.initializer}
        for node in self.nodes:
            if node.op_type == "Constant":
                self.values[node.output[0]] = numpy_helper.to_array(node.attribute[0].t)

    def all(self, *kinds):
        """The weights of every operation of these kinds, in their order."""
        return [[self.values[i] for i in node.input[1:4] if i in self.values]
                for node in self.nodes if node.op_type in kinds]


def matrix(weights):
    """[gate x 256][input] to blocks of 64 outputs."""
    blocks = weights.reshape(12, 64, 256)
    scale = (np.abs(blocks).max(2) / 127).astype("<f2")
    whole = np.clip(np.round(blocks / scale[..., None].astype("f4")), -127, 127).astype(np.int8)
    floats(scale)
    out.append(whole.reshape(12, 64, 128, 2).transpose(0, 2, 1, 3).tobytes())


def gru(weights):
    inputs, state, bias = (w[0] for w in weights)
    matrix(inputs)
    matrix(state)
    ours, theirs = bias[:768].reshape(3, 256), bias[768:].reshape(3, 256)
    # The gates add both offsets; the new content uses the second one apart.
    floats(np.stack([ours[0] + theirs[0], ours[1] + theirs[1], ours[2]]))
    floats(theirs[2])


def convolution(across, channels):
    floats(across[0].reshape(64, 3).T)
    floats(channels[0].reshape(64, 64).T)
    floats(channels[1])


def shortcut(weights):
    floats(weights[0].reshape(64))
    floats(weights[1])


def main(source, destination):
    archive = tarfile.open(source)

    graph = Graph(archive, "enc")
    conv, linear = graph.all("Conv"), graph.all("Einsum")
    floats(conv[0][0].reshape(64, 9).T)
    floats(conv[0][1])
    for first in (1, 3, 5):
        convolution(conv[first], conv[first + 1])
    lines = conv[7][0].reshape(64, 9)
    floats(lines[:32].T)
    floats(lines[32:].T)
    floats(conv[8][0].reshape(64, 64).T)
    floats(conv[8][1])
    convolution(conv[9], conv[10])
    floats(linear[0][0])
    floats(linear[1][0])
    gru(graph.all("GRU")[0])
    floats(linear[2][0])
    floats(graph.all("MatMul")[0][0])
    floats(graph.values["lsnr_fc.0.bias"])

    graph = Graph(archive, "erb_dec")
    conv, linear = graph.all("Conv", "ConvTranspose"), graph.all("Einsum")
    floats(linear[0][0])
    for weights in graph.all("GRU"):
        gru(weights)
    floats(linear[1][0])
    for first in (0, 3, 6):
        shortcut(conv[first])
        convolution(conv[first + 1], conv[first + 2])
    shortcut(conv[9])
    floats(conv[10][0].reshape(64, 3).T)
    floats(conv[10][1])

    graph = Graph(archive, "df_dec")
    conv, linear = graph.all("Conv"), graph.all("Einsum")
    floats(linear[0][0])
    for weights in graph.all("GRU"):
        gru(weights)
    floats(linear[1][0])
    floats(conv[0][0].reshape(10, 32, 5).transpose(0, 2, 1))
    floats(pad(conv[1][0].reshape(10, 10).T, 16))
    floats(pad(conv[1][1], 16))
    floats(pad(linear[2][0], 64))

    with open(destination, "wb") as file:
        file.write(b"".join(out))


if __name__ == "__main__":
    main(*sys.argv[1:])
