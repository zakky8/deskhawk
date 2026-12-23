# The sprite pack

`sprites/` holds every picture the overlay does not draw itself: `sprites.json` and the PNG files it names. The build puts all of them into the binary, so nothing is read from disk when DeskHawk runs. The pictures are original work, made for this project.

What is drawn at run time: all text, the shadows of the panels, the light of the lens on the capsule, the outline, the rings, the chevrons and the line of a drag, and everything in high contrast.

A broken pack stops the build, with a message that names the sprite, the field and the file. That covers a missing sprite from the list below, a missing PNG file, one that is not `size` times its scale (half a pixel may be rounded up or down), a frame that names no sprite, and a field of the wrong type or with a number out of range. The build reads only the header of a PNG file. If the picture itself cannot be decoded, that is found by the tests, and at run time the element is drawn flat.

## Put in a new pack

1. Empty `sprites/` and copy the new `sprites.json` and its PNG files into it, with no folders inside.
2. Run `cargo test -p deskhawk-overlay --lib`. The build stops at the first fault. The test `the_pack_is_complete` then also decodes every picture and looks for files that belong to nothing.
3. Run `cargo run -p deskhawk-overlay --example gallery -- target/presence-gallery` and look at the pictures in that folder.
4. If the new look has other measures (where the lens is in the mark's box, how far it lies over the capsule, distances in a line), change the constants in `src/style.rs`. Padding, text colours and shadows of the panels come from the JSON.

## What must hold

- The folder is at most 400 KB (409,600 bytes), and holds no file that `sprites.json` does not name.
- These sprites are there:
  - `mark-STATE`, the lens and its ring, for `idle`, `acting`, `waiting`, `paused`, `stopped`, `error` and `refused`, and two to four further frames that `mark-acting` names in `frames`;
  - `shadow-THEME`, which goes under the lens, and `brow-steel` (dark theme) and `brow-black` (light theme), which go over it. All parts of the mark have one size and one anchor;
  - `pointer-THEME` and `pointer-write-THEME`, the form it has while text is typed;
  - `result-confirmed`, `result-nochange`, `result-unverified`, `result-refused` and `result-failed`;
  - `panel-THEME`, `tag-THEME` and `keycap-THEME`, for `dark` and `light`;
  - `tray-STATE-THEME`, where the theme is that of the taskbar.
- `THEME` is `dark` or `light`.
- Each has a file for the scales `1`, `1.5`, `2` and `3`. A tray icon has `1`, `1.25`, `1.5` and `2` (16, 20, 24 and 32 pixels). It is never made from another size: for one without a file the flat glyph is drawn. A file is `size` times its scale, in pixels, rounded either way.
- PNG files are RGB or RGBA with straight alpha, which is what every tool writes.

## `sprites.json`

`{"version": 1, "sprites": {NAME: {...}}}`. Lengths are in dp, one pixel at 100 percent. Four numbers are top, right, bottom, left.

| Field | For | Meaning |
|---|---|---|
| `size` | all | Width and height |
| `anchor` | all | The point that is put in place: the tip of the pointer; for the mark, the middle of its disc and the top of its box |
| `files` | all | The file for each scale: `{"1": "mark-idle@1x.png", ...}` |
| `frames` | `mark-acting` | Names of the other sprites of its slow loop, in order. They have its size and anchor |
| `slice` | panel, tag, keycap | How much of each side is not stretched, from the edge of the sprite |
| `margin` | panel, tag, keycap | How far the sprite reaches out of the body, for a shadow in the picture. May be left out |
| `padding` | panel, tag, keycap | From the edge of the body to the text |
| `text` | panel, tag, keycap | Colours `main` and `quiet`, as `#RRGGBB` |
| `shadows` | panel, tag, keycap | A list of what is drawn under it at run time, the first on top: `dy`, `blur`, `spread`, `color`, `opacity`, as in a CSS box shadow. Left out: none |

In high contrast none of this is used: everything is drawn flat in the colours of the system.
