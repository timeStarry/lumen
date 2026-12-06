# Lumen AI Editing & Culling CLI Guide (`lumen-cli`)

Lumen ships a bundled, non-destructive, color-managed CLI (`lumen-cli`) designed for multimodal AI Agents (Antigravity, Claude Code, Codex, OpenCode, scripts). Originals are strictly read-only, all edits live in SQLite (`EditRecipe` v1) + optional `.xmp` sidecars, and every batch write supports atomic rollback (`edit.batch_undo`).

> **Self-Bootstrap**: Any AI Agent can run `lumen-cli skill` at any time to print this guide directly from the bundled binary.

## 1. Discover Libraries & Photos

```bash
# Check Lumen runtime capabilities and data directory
lumen-cli info

# List libraries
lumen-cli run library.list

# Search/filter assets (supports query, flag: pick|reject|none, min_rating, limit, offset)
lumen-cli run asset.list --json '{"library_id":"<lib_id>","flag":"pick","limit":50}'
```

## 2. Token-Efficient Vision Proxy Profiles

Never feed 20–60 MB camera RAW/JPEG originals directly to a multimodal model. Use `lumen-cli`'s sRGB color-managed proxy profiles (Adobe RGB / Display P3 are automatically converted to sRGB):

| Profile | Resolution | Typical Size | RAW Source (`--source auto`) | Best For |
| :--- | :--- | :--- | :--- | :--- |
| `ai-triage` | 512px long edge (q72) | ~25–40 KB | Camera embedded JPEG (fast) | Fast culling, pick/reject, rating |
| `ai-edit` | 1024px long edge (q80) | ~65–110 KB | **Sensor RAW demosaic** (WYSIWYG with export) | Exposure, WB, tone, HSL, local masks, crop |
| `ai-detail` | 1024px overview + 1:1 512px focus/center crop (q82) | ~130–180 KB | **Sensor RAW demosaic** (native 1:1) | High-ISO noise inspection, sharpness verification |

> All `preview` and `ai-context` JSON outputs include `"source_kind"` (`"raw_demosaic"`, `"embedded_jpeg"`, `"raster"`, etc.) so you always know the exact base decode source. Pass `--source raw` or `--source embedded` to override `--source auto`.

## 3. Recommended Multimodal Agent Loop

### Step A: Single-Call Context Bundle (`lumen-cli ai-context`)
Fetch EXIF metadata, current `EditRecipe`, focus point, quantitative tone/noise metrics (`analysis` + rich `optical`: OKLab percentiles, LSD horizon angle + confidence, FFCC WB estimate, HH1 MAD noise, matched Lensfun profile), and sRGB proxy JPEG(s) in one command:
```bash
lumen-cli ai-context --id <asset_id> --profile ai-edit --out-dir ./tmp-ai
```

### Step A2: Built-in Zero-Bloat Intelligent Auto-Edit (`lumen-cli auto` / `edit.batch_auto`)
Generate or commit Lumen's deterministic optical baseline (LSD auto-level, FFCC auto-WB, OKLab tone/color, MAD auto-denoise, Lensfun optics):
```bash
# Dry-run without mutating catalog
lumen-cli auto --id <asset_id> --actions all --style natural --strength 80 --dry-run

# Atomic per-photo batch auto-optimization (undoable via edit.batch_undo)
lumen-cli run edit.batch_auto --json '{"ids":["<id1>","<id2>"],"style":"natural","strength":80,"source":"ai"}'
```

### Step B: Batch Culling & Consistency Check via Contact Sheet (`lumen-cli contact-sheet`)
Inspect up to 16 photos in a single numbered grid JPEG (`#1`..`#16`) plus JSON manifest:
```bash
lumen-cli contact-sheet --ids <id1>,<id2>,<id3>,<id4> --tile 384 --out ./tmp-ai/sheet.jpg
```

### Step C: Sandbox Preview & Visual Verification (`--recipe` + `--compare-before`)
Test a proposed `EditRecipe` (including 8-band `hsl` and parametric `masks`) **without mutating the catalog** and render a Before | After side-by-side verification sprite:
```bash
lumen-cli preview --id <asset_id> --profile ai-edit \
  --recipe '{
    "tone":{"exposure":0.4,"highlights":-30,"shadows":20},
    "wb":{"mode":"custom","temp":5200,"tint":2},
    "hsl":{"red":{"s":18,"l":16},"yellow":{"h":-14,"s":20}},
    "masks":[{
      "name":"前景暗树",
      "shapes":[
        {"kind":"linear","x0":0.5,"y0":0.95,"x1":0.5,"y1":0.42},
        {"kind":"luma_range","op":"intersect","min":0.0,"max":0.45,"feather":0.15}
      ],
      "adjustments":{"exposure":-0.65,"contrast":16,"clarity":22}
    }]
  }' \
  --compare-before --out ./tmp-ai/verify.jpg
```

#### Selective Color (`hsl`) & Parametric Local Masks (`masks`) Reference
- **`hsl`** (`red | orange | yellow | green | aqua | blue | purple | magenta`): each channel accepts `{ "h": -100..100, "s": -100..100, "l": -100..100 }`. Neutral grays/snow (`chroma ≈ 0`) are automatically protected. Syncs bidirectionally with Lightroom `.xmp` (`crs:HueAdjustment*` / `SaturationAdjustment*` / `LuminanceAdjustment*`).
- **`masks`** (up to `8` ordered layers, `1..=4` shapes per layer):
  - Spatial coordinates are normalized `[0..1]` in the oriented full frame (anchored to the photo even if cropped).
  - Shape kinds (`op`: `"add"` default, `"subtract"`, `"intersect"`; optional `"invert": true`):
    - `{"kind":"linear","x0":0.5,"y0":0.95,"x1":0.5,"y1":0.45}` — `1.0` at `(x0,y0)` fading smoothly to `0.0` at `(x1,y1)`.
    - `{"kind":"radial","cx":0.5,"cy":0.5,"rx":0.28,"ry":0.28,"rotation":0,"feather":50}` — elliptical radial gradient.
    - `{"kind":"luma_range","min":0.0,"max":0.45,"feather":0.15}` — perceptual luminance band (`0..1`).
    - `{"kind":"color_range","hue":5,"hue_width":30,"min_sat":0.15,"feather":0.35}` — perceptual hue (`0..360°`) + saturation range.
  - Per-mask `adjustments`: `exposure` (`-4..4`), `contrast`, `highlights`, `shadows`, `whites`, `blacks`, `temp` (relative `-100..100`), `tint` (relative `-100..100`), `saturation`, `clarity` (`-100..100`), plus layer-level `opacity` (`0..100`), `invert`, `enabled`.

### Step D: Commit Non-Destructive Edit (`edit.set` / `edit.batch_apply`)
```bash
# Single photo (JSON merge patch — preserves untouched sections)
lumen-cli run edit.set --json '{"id":"<asset_id>","patch":{"tone":{"exposure":0.6,"highlights":-35,"shadows":25}}}'

# Shared patch across many photos (1 atomic batch_id)
lumen-cli run edit.batch_apply --json '{"ids":["<id1>","<id2>"],"patch":{"color":{"vibrance":18}},"label":"AI 暖调润色","source":"ai"}'

# Heterogeneous per-photo recipes/patches in ONE atomic transaction (1 single batch_id for all N photos!)
lumen-cli run edit.batch_apply --json '{
  "items":[
    {"id":"<id1>","patch":{"tone":{"exposure":-0.3},"hsl":{"red":{"l":15}}}},
    {"id":"<id2>","patch":{"wb":{"mode":"custom","temp":5100,"tint":0},"masks":[{"name":"压暗前景","shapes":[{"kind":"linear","x0":0.5,"y0":0.95,"x1":0.5,"y1":0.45}],"adjustments":{"exposure":-0.6}}]}}
  ],
  "label":"九张冷调精修",
  "source":"ai"
}'

# Atomic rollback of the entire batch (restores every photo to its exact prior state)
lumen-cli run edit.batch_undo --json '{"batch_id":"<batch_id>"}'
```

### Step E: Non-Destructive Super-Resolution (`lumen-cli upscale`) & Local ONNX Packs (`ai.packs.*`)
Generate a 2× or 4× upscaled derived photo (uses installed local ONNX Real-ESRGAN model when present, otherwise transparently falls back to built-in linear-light Lanczos3 + edge-aware detail reconstruction; originals are never overwritten and local outputs are indexed immediately):
```bash
# 2x JPEG alongside original (auto-indexed into catalog)
lumen-cli upscale --id <asset_id> --scale 2 --format jpg

# 4x TIFF in SuperRes/ subfolder
lumen-cli upscale --id <asset_id> --scale 4 --format tiff --subfolder

# Inspect installed ONNX super-resolution model packs and ONNX Runtime status
lumen-cli run ai.packs.list
lumen-cli run ai.packs.verify
```

## 4. Safety Rails
- Always create a snapshot (`edit.snapshot.create` with `"source":"ai"`) or record the returned `batch_id` before large automated adjustments.
- For batch edits (> 5 photos), visually verify 2–3 representative photos via `--compare-before` before calling `edit.batch_apply`.
- `edit.set` validates all ranges (`exposure: -5..5`, `angle: -45..45`, `temp: 2000..20000`, `detail.denoise_mode: "fast"|"ai"`) and rejects video assets safely.
- Use `lumen-cli stdio` for high-throughput persistent sessions over newline-delimited JSON without per-command process startup overhead.
