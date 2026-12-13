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
`ai-context` returns metadata, the current recipe, diagnostics and paths to the generated proxies. Check `warnings` when optional focus or optical analysis is unavailable. A missing focus point does not establish where the camera focused.
```bash
lumen-cli ai-context --id ASSET_ID --profile ai-edit --out-dir ./tmp-ai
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

### Preview the complete candidate recipe
`--recipe` accepts an entire `EditRecipe` object, `@file` or stdin (`-`). Omitted sections use defaults. To preserve existing edits, start with the current recipe and merge the intended adjustments before previewing. `--compare-before` shows the current edit beside the candidate without changing the stored recipe.
```bash
lumen-cli preview --id ASSET_ID --profile ai-edit \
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

### Save and undo adjustments
```bash
# Single photo (JSON merge patch — preserves untouched sections)
lumen-cli run edit.set --json '{"id":"<asset_id>","patch":{"tone":{"exposure":0.6,"highlights":-35,"shadows":25}}}'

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
