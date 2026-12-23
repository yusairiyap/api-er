# How api-er looks in pictures

For banners, release pictures, social posts and slides. Follow this and anything new looks like it came from the same hand. `banner.html` in this folder is the reference: copy it, do not start from nothing.

## The idea

A quiet night-blue stage, one big smile, and the **real app** doing something real. The app is the picture. Everything else steps back.

## The name

- Always lowercase: api-er. In running text it is written with a dash.
- As a logo the dash is the smile: a curve with round ends between `api` and `er`, in Figtree Bold, tracking -0.035em. Copy the SVG from `banner.html`: `M8 9 Q37 49 66 9` in a 74 x 40 box, stroke 13, beside 92 px letters.
- The smile is green (`#5fd3a0`) and the letters are near white (`#e9edf6`). Do not turn, outline or shade it, and never show a frown in promotion.
- The app icon is `crates/app/assets/icon.svg`. Use it alone where the name does not fit.

## Words

- The line: **The API client that smiles back.** After it, at most three plain facts: *Native Rust, one file, no account.*
- "smiles back" is green and bold. It is the only coloured text.
- Sentence case, short, no exclamation marks, no "blazing", "ultimate" or "revolutionary".
- Only numbers that were measured, with how they were measured close by. No digs at other tools by name.

## Colours

| What | Value |
| --- | --- |
| Stage, top to bottom | `#0b0f19` to `#111a2b` |
| Glow behind the window | `#1d6f8a` at 53% |
| Glow at the lower left | `#3b5bdb` at 33% |
| Glow at the lower right | `#4bc98a` at 25% |
| Name | `#e9edf6` |
| Line under it | `#c3ccde` |
| Smile and the one highlight | `#5fd3a0` |
| Accent, as in the app (Lagoon) | `#35b6d1` |
| Edge of a window | white at 14%, 1 px |

Glows are large, soft and behind things. No other gradients, no patterns, no stock pictures, no drawn people or devices.

## Type

Figtree for everything, from `crates/app/assets/fonts`: Bold for the name and the highlight, Medium for the rest. JetBrains Mono only appears inside the app itself.

## Layout

Sizes are for a 1600 x 960 stage. Keep the proportions for other sizes.

1. Name centred at the top, 92 px, 50 px from the edge.
2. One line under it, 33 px. Then air.
3. One window in front, straight and centred, about two thirds of the width. This is the feature the picture is about.
4. Up to two cut-outs of other features over its lower corners, turned 2.5 degrees outwards (`rotateZ`) with 11 degrees of depth (`rotateY`). They may touch the edge of the stage.
5. A cut-out covers empty parts of the window only. The answer line with its smile, the address and Send always stay visible.
6. A cut-out ends where something ends: no half words, no half buttons at its top or sides.
7. Windows have 14 px corners and a deep soft shadow, the front one also a faint accent glow. The stage has 28 px corners on a see-through background, so it sits well on light and dark pages.

One picture for each place. Not a gallery.

## What the app shows

- Always real pictures from the tool below, never drawn or edited ones.
- Dark look, Lagoon accent, Slate base, no frosted glass. Light only when the light look is the subject.
- The story is a **coffee shop**: drinks, orders, a till out of paper, Ada who orders and Grace who brews. No real companies, people, hosts, tokens or data, ever.
- The answer in front is a good one, with its smile and passed tests. Errors belong in a log, a few lines at most.

## Make it

On Windows. Neither step shows a window.

```
cargo test -p api-er -- --ignored take_the_pictures
powershell -ExecutionPolicy Bypass -File tools/banner.ps1
```

The first runs the real app on a coffee shop that only exists on this computer (`crates/app/src/shots.rs`) and leaves pictures, light and dark, in `target/pictures`. For another scene, add it to `album` there. The second draws `banner.html` as `banner.png` at twice its size.

For something new, copy `banner.html` to `docs/<name>.html`, change it, and run `tools/banner.ps1 -Page <name> -Width 1200 -Height 630`. Usual sizes: 1280 x 640 for GitHub's social preview, 1200 x 630 for links, 1080 x 1080 for a square post.

Look at the result at full size and at 800 px wide, where most people see it. The name, the line and the smile must still read.
