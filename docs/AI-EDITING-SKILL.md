# Lumen AI Editing & Culling CLI Guide (`lumen-cli`)

Use the bundled `lumen-cli` to inspect photographs and store non-destructive edits in SQLite (`EditRecipe` v1). Edits may also sync to `.xmp` sidecars, depending on catalog settings. Never pass an original photo as an output path. Keep contact sheets, proxies and EXIF local unless the photographer explicitly requests sharing them.

Run `lumen-cli skill` to print this guide without opening a catalog. If the desktop app supplied a specific binary and `--data-dir`, use that pair throughout the session. The examples below abbreviate it as `lumen-cli`. Replace placeholder IDs with values from the catalog.

## 1. Discover Libraries & Photos

```bash
# Confirm data_dir before making changes. An explicit --data-dir overrides NEBULUME_DATA_DIR.
lumen-cli info

# List libraries
lumen-cli run library.list

# rating is the inclusive minimum. Other filters include query, flag, rating_max, limit and offset.
lumen-cli run asset.list --json '{"library_id":"<lib_id>","flag":"pick","rating":3,"limit":50}'
```

For long requests or shell quoting issues, use `--json '@batch.json'` or pipe one UTF-8 JSON object to `--json -`. Keep credentials out of command arguments and files. Use `--compact` for a single-line result. A nonzero exit code means the command failed. For service errors, read the JSON `code` and `message` from stderr.

## 2. Token-Efficient Vision Proxy Profiles

Never feed 20–60 MB camera RAW/JPEG originals directly to a multimodal model. Use `lumen-cli`'s sRGB color-managed proxy profiles (Adobe RGB / Display P3 are automatically converted to sRGB):

| Profile | Resolution | Typical Size | RAW Source (`--source auto`) | Best For |
| :--- | :--- | :--- | :--- | :--- |
| `ai-triage` | 512px long edge (q72) | ~25–40 KB | Camera embedded JPEG (fast) | Fast culling, pick/reject, rating |
| `ai-edit` | 1024px long edge (q80) | ~65–110 KB | Sensor RAW when supported | Exposure, WB, tone, HSL, local masks, crop |
| `ai-detail` | 1024px overview + up to 512px focus/center crop (q82) | ~130–180 KB | Sensor RAW when supported | High-ISO noise inspection, sharpness verification |

Check `source_kind` in preview JSON or `proxy.source_kind` in `ai-context`. A RAW request can fall back to an embedded camera JPEG. Only treat the result as sensor-rendered when it reports `raw_demosaic`. Pass `--source raw` or `--source embedded` to choose a preference. `ai-detail` crops the pixels actually decoded, which may be a smaller preview on remote or unsupported sources.

Use a new output path for every file. If a target exists, `E_EXISTS` preserves it. For a two-file preview, check the error message for a completed first file if a second process claimed the detail path during rendering. `ai-context` creates its output directory. Other output directories must already exist.

## 3. Recommended Multimodal Agent Loop

### Inspect one photo
`ai-context` returns metadata, the current recipe + `edit_hash`, `optical` diagnostics (including `aesthetic_signature`: dominant color poles, `suppress_candidate_hues`, and 3×3 `spatial_light_flow`), `critic` (when already edited), and paths to the generated proxies. Check `warnings` when optional focus or optical analysis is unavailable. A missing focus point does not establish where the camera focused.
```bash
lumen-cli ai-context --id ASSET_ID --profile ai-edit --out-dir ./tmp-ai
```

### Inspect 1 to 4 regions at native 1:1 resolution
Use `inspect` to check face skin tones, sky highlights, shadow noise, or subject/background EV separation at native 1:1 pixels before committing:
```bash
# Shorthand --boxes ("name:x,y,w,h" or point "name:x,y", separated by ';')
lumen-cli inspect --id ASSET_ID \
  --boxes "subject:0.35,0.20,0.28,0.30;sky:0.05,0.02,0.90,0.22" \
  --patch '{"tone":{"highlights":-45,"shadows":20},"presence":{"dehaze":15}}' \
  --out ./tmp-ai/inspect_1to1.jpg
```
Returns per-region `before`/`after` OKLab (`oklab_l/a/b`, `chroma`, `hue_deg`), `luma_p05/p50/p95`, `noise_std`, and pairwise `before_ev_gap` / `after_ev_gap`, with `1B/1A`..`4B/4A` badges on the sheet.

### Sample a point (`sample`) for exact mask picking
Use `sample` to measure a specific pixel neighborhood (e.g., golden tree bark, sky, skin, neon) and get ready-to-paste `suggested_color_range` and `suggested_luma_range` mask shapes aligned with Lumen's mask space:
```bash
lumen-cli sample --id ASSET_ID --point 0.48,0.42 --radius 0.02
```

### Compare 1 to 3 candidate directions in one shot (`variants`)
Render Original (`0`) + up to 3 candidate patches/recipes (`1`, `2`, `3`) in a single 2×2 badged grid JPEG with per-variant `critic` scores and `luma_hist_16`:
```bash
lumen-cli variants --id ASSET_ID --patches @warm.json,@cool.json,@film.json --out ./tmp-ai/grid.jpg --overwrite
```

### Evaluate automatic adjustments
`auto` saves edits unless you pass `--dry-run`. Use the returned `recipe` field to preview a proposed change before committing it.
```bash
# Dry-run without mutating catalog
lumen-cli auto --id ASSET_ID --actions all --style natural --strength 80 --dry-run

# Atomic per-photo batch auto-optimization (undoable via edit.batch_undo)
lumen-cli run edit.batch_auto --json '{"ids":["<id1>","<id2>"],"style":"natural","strength":80,"source":"ai"}'
```

### Compare a group of photos
Inspect up to 16 photos in a single numbered JPEG. Use the JSON manifest to match tile numbers to asset IDs.
```bash
lumen-cli contact-sheet --ids ID1,ID2,ID3,ID4 --tile 384 --out ./tmp-ai/sheet.jpg
```

### Preview incremental edits (`--patch`, `--delta`, `--compare-original`, `--show-mask`) & read Critic feedback
Prefer `--patch` (JSON merge patch on top of the saved recipe) or `--delta` (additive numeric nudges, automatically clamped with `clamped_fields` reported) instead of resending a full `--recipe`.
- Use `--compare-before` (with `--recipe`/`--patch`/`--delta`) to compare **saved edit vs proposed**.
- Use `--compare-original` (with or without a candidate) to compare **unedited original vs saved/proposed** (works even after `edit.set`!).
- Use `--show-mask <mask_id|name|all>` to render a translucent ruby coverage overlay and verify mask boundaries visually before committing.
- Use `--clip-overlay` to paint highlight-clipped pixels red and shadow-crushed pixels blue (matching desktop `J` zebra); `analysis.luma_hist_16` also gives a compact 16-bin luminance percentage histogram.
- Pass `--overwrite` on `preview` / `inspect` / `variants` to reuse temporary working file paths (strictly refuses to overwrite any catalog library directory or original photo).

Every non-identity `preview` automatically returns **`critic`** (geometry-aligned original vs graded):
- **Physical Safety Gate** (`verdict`: `PASS | WARN | FAIL`, `score`: `0..100`, 5 relative-delta checks: `highlight_clip`, `shadow_crush`, `skin_locus`, `gamut_oversat`, `shadow_noise`) — fix any `FAIL` and review `WARN` suggestions before saving.
- **`tone_percentiles`** (`before/after P05/P50/P95`) — verify black anchor, midtone lift, and highlight airiness quantitatively.
- **Decoupled `aesthetic` Diagnostics** (`craft_score`, `flags`: `muddy_highlights`, `flat_lighting`, `muddy_neutral_soup`, `cluttered_palette`, `neon_plastic_glare`, `overlifted_mist_shadows`, plus actionable `suggestions`) — catches flat or muddy outputs even when physical checks pass.

```bash
# Incremental patch + side-by-side comparison + Critic check
lumen-cli preview --id ASSET_ID --profile ai-edit \
  --patch '{
    "tone":{"exposure":0.35,"highlights":-35,"shadows":22,"blacks":-8},
    "presence":{"dehaze":12,"clarity":10,"texture":8,"orton":0},
    "curve":{"luma":[[0,0.01],[0.25,0.22],[0.75,0.79],[1,1]]},
    "color_grading":{"shadows":{"hue":220,"sat":10,"luma":0},"highlights":{"hue":42,"sat":8,"luma":0},"balance":0,"blending":50},
    "color":{"vibrance":14,"density":12},
    "hsl":{"red":{"s":12,"l":8},"yellow":{"h":-12,"s":14}},
    "vignette":{"amount":-18,"midpoint":50,"feather":65,"highlight_protect":70},
    "grain":{"amount":12,"size":24,"roughness":45}
  }' \
  --compare-before --out ./tmp-ai/verify.jpg

# Small additive nudge on top of saved edits
lumen-cli preview --id ASSET_ID --profile ai-edit \
  --delta '{"tone":{"exposure":-0.15,"highlights":-10},"presence":{"clarity":6}}' \
  --compare-before --out ./tmp-ai/nudge.jpg

# Visualize mask boundaries directly with ruby coverage overlay
lumen-cli preview --id ASSET_ID --profile ai-edit --show-mask all --out ./tmp-ai/masks.jpg

# Compare unedited original vs saved edit (after edit.set)
lumen-cli preview --id ASSET_ID --profile ai-edit --compare-original --out ./tmp-ai/final_compare.jpg
```

#### Complete `EditRecipe` v1 Schema Quick Reference
| Section | Fields & Legal Ranges (Defaults) |
| :--- | :--- |
| `geometry` | `crop` (`{x,y,width,height}` in `0..1`), `angle` (`-45..45°`, `0`), `rotate_90` (`0\|90\|180\|270`), `flip_h`/`flip_v` (`false`), `aspect_preset` (`free\|original\|3:2\|4:3\|16:9\|4:5\|1:1`) |
| `optics` | `enabled` (`false`), `profile_mode` (`auto\|manual\|off`), `distortion` (`-100..100`), `vignetting` (`-100..100`), `tca_enabled` (`false`) |
| `wb` | `mode` (`as_shot\|auto\|custom\|daylight\|cloudy\|shade\|tungsten\|fluorescent\|flash`), `temp` (`2000..50000 K`, neutral ref `5500`), `tint` (`-150..150`, `0`) |
| `tone` | `exposure` (`-5..5 EV`), `contrast`/`highlights`/`shadows`/`whites`/`blacks` (`-100..100`, `0`) |
| `presence` | `dehaze` (`-100..100`), `clarity` (`-100..100`), `texture` (`-100..100`), `orton` (`0..100`) |
| `curve` | `rgb`, `red`, `green`, `blue`, `luma` (each `2..16` `[x,y]` points in `0..1`; `luma` adjusts contrast without shifting saturation) |
| `calibration` | `shadow_tint` (`-100..100`), `red`/`green`/`blue`: `{hue: -100..100, sat: -100..100}` (white-point-preserving 3×3 Rodrigues primary rotation) |
| `color_grading` | `shadows`, `midtones`, `highlights` (each `{hue: 0..360, sat: 0..100, luma: -100..100}`), `balance` (`-100..100`, `0`), `blending` (`0..100`, `50`) |
| `color` | `vibrance` (`-100..100`), `saturation` (`-100..100`), `density` (`-100..100`, positive deepens rich hues while protecting skin/neutrals) |
| `hsl` | `red\|orange\|yellow\|green\|aqua\|blue\|purple\|magenta`: `{h, s, l}` each `-100..100` (neutral grays/snow protected) |
| `masks` | Up to `8` layers (`id`, `name`, `enabled`, `invert`, `opacity: 0..100`, `1..4` shapes, `adjustments`) |
| `detail` | `denoise_mode` (`fast\|ai`), `chroma` (`0..100`), `luma` (`0..100`), `detail` (`0..100`, `50`), `sharpness` (`0..100`), `sharpness_mask` (`0..100`) |
| `vignette` | `amount` (`-100..100`), `midpoint` (`0..100`, `50`), `roundness` (`-100..100`, `0`), `feather` (`0..100`, `50`), `highlight_protect` (`0..100`, `50`) |
| `grain` | `amount` (`0..100`), `size` (`10..100`, `25`), `roughness` (`0..100`, `50`) |
| `super_res` | `scale` (`1\|2\|4`) |

#### Parametric Local Masks (`masks`) Reference
- Spatial coordinates are normalized `[0..1]` in the oriented full frame (anchored to the photo even if cropped).
- Shape kinds (`op`: `"add"` default, `"subtract"`, `"intersect"`; optional `"invert": true`):
  - `{"kind":"linear","x0":0.5,"y0":0.95,"x1":0.5,"y1":0.45}` — `1.0` at `(x0,y0)` fading smoothly to `0.0` at `(x1,y1)`.
  - `{"kind":"radial","cx":0.5,"cy":0.5,"rx":0.28,"ry":0.28,"rotation":0,"feather":50}` — elliptical radial gradient.
  - `{"kind":"luma_range","min":0.0,"max":0.45,"feather":0.15}` — perceptual luminance band (`0..1`).
  - `{"kind":"color_range","hue":5,"hue_width":30,"min_sat":0.15,"feather":0.35}` — perceptual hue (`0..360°`) + saturation range.
  - `{"kind":"semantic","target":"subject","feather":0.15}` — local ONNX semantic mask (`subject`/`background` via `mask-subject`, `sky`/`person`/`foliage`/`water`/`building` via `mask-scene`). Inspect pack readiness & coverage first via `lumen-cli run edit.semantic_masks --json '{"id":"<asset_id>"}'`; if a pack is absent, `preview` reports `missing_semantic_packs` cleanly instead of fabricating masks.
- Per-mask `adjustments`: `exposure` (`-4..4`), `contrast`, `highlights`, `shadows`, `whites`, `blacks`, `temp` (`-100..100`), `tint` (`-100..100`), `saturation` (`-100..100`), `hue` (`-180..180`), `clarity`, `dehaze`, `texture` (`-100..100`).

### Save, guard concurrent edits (`expected_edit_hash` & `locked_fields`), and undo
- Use `lumen-cli run edit.get --json '{"id":"<asset_id>"}'` to read the saved recipe + `edit_hash` without rendering any image.
- `edit.set` returns the updated asset along with **`edit_hash`**, plus **`clamped_fields`** (when `delta` clamped) and **`blocked_locked_fields`** (when `locked_fields` blocked a mutation).
- Pass `expected_edit_hash: null` (or `"none"`) to assert the photo currently has no edits, or pass the exact `edit_hash` string from `edit.get` / previous `edit.set` / `preview`.
```bash
# Single photo merge patch with optimistic lock and field protection
lumen-cli run edit.set --json '{
  "id":"<asset_id>",
  "patch":{"tone":{"exposure":0.35,"highlights":-35,"shadows":22}},
  "expected_edit_hash":null,
  "locked_fields":["geometry"]
}'

# Incremental numeric delta (auto-clamps and reports clamped_fields + new edit_hash)
lumen-cli run edit.set --json '{"id":"<asset_id>","delta":{"tone":{"exposure":-0.1}}}'

# Shared patch across many photos (1 atomic batch_id)
lumen-cli run edit.batch_apply --json '{"ids":["<id1>","<id2>"],"patch":{"color":{"vibrance":18}},"label":"AI 暖调润色","source":"ai"}'

# Apply a different patch per asset in a single transaction
lumen-cli run edit.batch_apply --json '{
  "items":[
    {"id":"<id1>","patch":{"tone":{"exposure":-0.3},"hsl":{"red":{"l":15}}}},
    {"id":"<id2>","patch":{"wb":{"mode":"custom","temp":5100,"tint":0},"masks":[{"name":"压暗前景","shapes":[{"kind":"linear","x0":0.5,"y0":0.95,"x1":0.5,"y1":0.45}],"adjustments":{"exposure":-0.6}}]}}
  ],
  "label":"两张冷调精修",
  "source":"ai"
}'

# Undo the batch only if the affected recipes have not changed since
lumen-cli run edit.batch_undo --json '{"batch_id":"<batch_id>"}'
```

Check `updated` and `skipped` before reporting success. Keep each non-null `batch_id` from `edit.batch_apply` or `edit.batch_auto`. A later edit or crop can make `edit.batch_undo` return `E_CONFLICT`. A missing asset returns `E_NOT_FOUND`. In either case, review the affected photos before retrying. A single `edit.set` has no batch ID. For an undo point, first call `edit.snapshot.create` with `{"asset_id":"<id>","name":"Before adjustment","source":"ai"}`.

### Create a derived high-resolution copy
Generate a 2× or 4× upscaled derived photo (uses installed local ONNX Real-ESRGAN model when present, otherwise transparently falls back to built-in linear-light Lanczos3 + edge-aware detail reconstruction; originals are never overwritten and local outputs are indexed immediately):
```bash
# 2x JPEG alongside original (auto-indexed into catalog)
lumen-cli upscale --id ASSET_ID --scale 2 --format jpg

# 4x TIFF in SuperRes/ subfolder
lumen-cli upscale --id ASSET_ID --scale 4 --format tiff --subfolder

# Inspect installed ONNX super-resolution model packs and ONNX Runtime status
lumen-cli run ai.packs.list
lumen-cli run ai.packs.verify
```

## 4. Automation checks

- Inspect a representative sample with `--compare-before` before applying a batch. Confirm the user's intended scope and the list of affected IDs.
- Use global exposure from −5 to +5, rotation from −45° to +45°, and white balance temperature from 2000 to 50000 K. Editing requires a still image.
- Use `lumen-cli stdio` to keep a local session open. Send one JSON request per line, for example `{"id":1,"command":"library.list","params":{}}`. Check every response for `error`, even when the process exits successfully. The input limit is 32 MiB per request.
- For a user-requested import that needs progress or cancellation, start `stdio --live-import`. Give each in-flight request a unique integer or nonblank string `id` and match replies by that ID. While waiting for `import.plan`, use `import.plan.status` or `import.plan.cancel` with the same `scan_id`. During `import.execute`, use `import.status` or `import.cancel` with the reviewed `plan_id`. Other commands wait for the active task, blocking later control messages. Keep reading until the task replies.
- A one-shot `run library.fingerprint.start` or `run library.capture_index.start` waits for completion. For polling and cancellation, keep a single `stdio` session open until the job reaches a terminal state. Fingerprinting remote assets can download entire originals.
