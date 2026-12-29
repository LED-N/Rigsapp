"""Convert MediaPipe's selfie segmentation network for rigsapp-backdrop.

    python scripts/person_model.py selfie_segmenter_landscape.tflite crates/rigsapp-backdrop/model/person.bin

Input: https://storage.googleapis.com/mediapipe-models/image_segmenter/selfie_segmenter_landscape/float16/latest/selfie_segmenter_landscape.tflite
(Google, Apache License 2.0, see crates/rigsapp-backdrop/model/README.md). The weights are kept
as they are (16-bit floats); only the container changes, so that a small reader is enough.
Needs the Python packages "tflite" and "numpy".

Little-endian. "RGPN", version u16, tensors u16, operations u16, input u16, output u16; then
per tensor height, width, channels (u16 each); then per operation:
kind u8, activation u8, kernel u8, stride u8, first input u16, second input u16 (0xFFFF none),
output u16, number of weights u32, weights then biases (f16).
Weights: [input channel][output channel] for a 1x1 convolution, else
[row][column][input channel][output channel]; [row][column][channel] when depthwise.
"""
import struct
import sys

import numpy as np
from tflite import (ActivationFunctionType, BuiltinOperator, Conv2DOptions,
                    DepthwiseConv2DOptions, Model, Padding, ResizeBilinearOptions)

CONV, DEPTHWISE, MEAN, MUL, ADD, DOUBLE, UPCONV = range(7)
NONE, RELU, HARD_SWISH, SIGMOID = range(4)
ABSENT = 0xFFFF


def main(source, destination):
    data = open(source, "rb").read()
    model = Model.GetRootAsModel(data, 0)
    graph = model.Subgraphs(0)
    names = {v: k for k, v in vars(BuiltinOperator).items() if isinstance(v, int)}
    weights = {}
    operations = []

    def options(operator, kind):
        table = operator.BuiltinOptions()
        result = kind()
        result.Init(table.Bytes, table.Pos)
        return result

    for index in range(graph.OperatorsLength()):
        operator = graph.Operators(index)
        code = model.OperatorCodes(operator.OpcodeIndex())
        name = names[max(code.BuiltinCode(), code.DeprecatedBuiltinCode())]
        inputs = [int(i) for i in operator.InputsAsNumpy()]
        output = int(operator.Outputs(0))
        if name == "DEQUANTIZE":
            tensor = graph.Tensors(inputs[0])
            raw = model.Buffers(tensor.Buffer()).DataAsNumpy()
            weights[output] = np.frombuffer(raw.tobytes(), "<f2").reshape(tensor.ShapeAsNumpy())
            continue
        entry = {"act": NONE, "kernel": 1, "stride": 1, "a": inputs[0], "b": ABSENT, "out": output,
                 "weights": b""}
        if name == "CONV_2D":
            o = options(operator, Conv2DOptions)
            assert o.FusedActivationFunction() == ActivationFunctionType.NONE
            w = weights[inputs[1]]
            assert o.Padding() == Padding.SAME or w.shape[1] == 1
            entry.update(kind=CONV, kernel=w.shape[1], stride=o.StrideH())
            entry["weights"] = w.transpose(1, 2, 3, 0).tobytes() + weights[inputs[2]].tobytes()
        elif name == "DEPTHWISE_CONV_2D":
            o = options(operator, DepthwiseConv2DOptions)
            assert o.DepthMultiplier() == 1 and o.DilationHFactor() == 1 and o.Padding() == Padding.SAME
            w = weights[inputs[1]]
            entry.update(kind=DEPTHWISE, kernel=w.shape[1], stride=o.StrideH())
            entry["weights"] = w.tobytes() + weights[inputs[2]].tobytes()
        elif name == "CUSTOM":
            assert code.CustomCode() == b"Convolution2DTransposeBias"
            w = weights[inputs[1]]
            assert w.shape[1:3] == (2, 2)
            entry.update(kind=UPCONV, kernel=2, stride=2)
            entry["weights"] = w.transpose(1, 2, 3, 0).tobytes() + weights[inputs[2]].tobytes()
        elif name == "MEAN":
            entry.update(kind=MEAN)
        elif name in ("MUL", "ADD"):
            entry.update(kind=MUL if name == "MUL" else ADD, b=inputs[1])
        elif name == "RESIZE_BILINEAR":
            o = options(operator, ResizeBilinearOptions)
            assert o.HalfPixelCenters() and not o.AlignCorners()
            entry.update(kind=DOUBLE)
        else:
            # An activation belongs to the operation before it.
            act = {"RELU": RELU, "HARD_SWISH": HARD_SWISH, "LOGISTIC": SIGMOID}[name]
            made = next(e for e in operations if e["out"] == inputs[0])
            assert made["act"] == NONE
            made.update(act=act, out=output)
            continue
        operations.append(entry)

    used = sorted({e[k] for e in operations for k in ("a", "b", "out")} - {ABSENT})
    number = {tensor: place for place, tensor in enumerate(used)}
    number[ABSENT] = ABSENT
    out = bytearray(b"RGPN")
    out += struct.pack("<5H", 1, len(used), len(operations), number[int(graph.Inputs(0))],
                       number[int(graph.Outputs(0))])
    for tensor in used:
        out += struct.pack("<3H", *graph.Tensors(tensor).ShapeAsNumpy()[1:])
    for e in operations:
        out += struct.pack("<4B3HI", e["kind"], e["act"], e["kernel"], e["stride"], number[e["a"]],
                           number[e["b"]], number[e["out"]], len(e["weights"]) // 2)
        out += e["weights"]
    open(destination, "wb").write(out)
    print(len(operations), "operations,", len(out), "bytes")


main(*sys.argv[1:])
