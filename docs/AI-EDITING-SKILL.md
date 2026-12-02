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

| Profile | Resolution | Typical Size | Best For |
| :--- | :--- | :--- | :--- |
| `ai-triage` | 512px long edge (q72) | ~25–40 KB | Fast culling, pick/reject, rating |
| `ai-edit` | 1024px long edge (q80) | ~65–110 KB | Exposure, WB, tone, color, crop/straighten |
| `ai-detail` | 1024px overview + 1:1 512px focus/center crop (q82) | ~130–180 KB | High-ISO noise inspection, sharpness verification |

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
Test a proposed `EditRecipe` **without mutating the catalog** and render a Before | After side-by-side verification sprite:
```bash
lumen-cli preview --id <asset_id> --profile ai-edit \
  --recipe '{"tone":{"exposure":0.6,"highlights":-35,"shadows":25},"wb":{"mode":"custom","temp":5850,"tint":4}}' \
  --compare-before --out ./tmp-ai/verify.jpg
```

### Step D: Commit Non-Destructive Edit (`edit.set` / `edit.batch_apply`)
```bash
# Single photo (JSON merge patch — preserves untouched sections)
lumen-cli run edit.set --json '{"id":"<asset_id>","patch":{"tone":{"exposure":0.6,"highlights":-35,"shadows":25}}}'

# Batch apply (atomic transaction with undoable batch_id)
lumen-cli run edit.batch_apply --json '{"ids":["<id1>","<id2>"],"patch":{"color":{"vibrance":18}},"label":"AI 暖调润色","source":"ai"}'

# Atomic rollback of any batch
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
