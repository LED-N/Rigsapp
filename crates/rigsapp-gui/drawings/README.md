# Drawings of the devices

One file per model, `<brand>/<id>.svg`: adding a drawing is adding a file, `build.rs` puts it in the program and
`src/drawings.rs` finds it. `<id>` is the device's id in `devices/*.toml` when it has one. Drawn by us, from the look and
the sizes of the real device: no picture or outline of a maker or of another project is copied.

- `<svg viewBox="0 0 W H" data-kind="mouse" data-names="pro x superlight 2|pro x 2">`: the size in units, the kind
  (`mouse`, `keyboard`, `headset`, `webcam`, `microphone`, `gamepad`, `other`) and what the names Windows or the device
  give contain, in lower case. The longest name found wins.
- `<path d="…">` only, with absolute `M L H V C Z`: the clicks on a button follow the same outline.
- `class`: what the part is made of (`MATERIALS` in `build.rs`, painted by `Paint` in `ui/model.slint`); or
  `fill="#RRGGBB"` for a colour of the device itself; or `stroke="#RRGGBB" stroke-width="…"` for a line.
- `id`: on a mouse, the button of that id in its `devices/*.toml` (`left`, `middle`, `dpi`…): the whole part is clicked.
  `zone-<id>`: where a lighting zone shows.
- A keyboard: a key is 20 units, the light around it a line of `stroke-width="0.9"`, its name a line of `1.6`, at the
  places of the layout in `devices/*.toml`. `src/sprites/keyboards.rs` finds the keys by these lines and lights them in
  their colours of now: the drawing always stands for the device, the grid of keys only for one without a drawing.

`any/any-<kind>.svg`: the device of no model in particular, for a lit device without a drawing (page Lumières). It has no
`data-names`, so no device is mistaken for it.
