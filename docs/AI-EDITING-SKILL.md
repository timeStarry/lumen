# Lumen AI Editing CLI Guide (`neb`)

Lumen exposes a non-destructive, color-managed CLI (`neb`) designed specifically for multimodal AI Agents. Originals are strictly read-only, all edits live in SQLite (`EditRecipe` v1) + optional `.xmp` sidecars, and every batch write supports atomic rollback (`edit.batch_undo`).

## 1. Token-Efficient Vision Proxy Profiles

Never feed 20–60 MB camera RAW/JPEG originals directly to a multimodal model. Use `neb`'s sRGB color-managed proxy profiles (Adobe RGB / Display P3 are automatically converted to sRGB):

| Profile | Resolution | Typical Size | Best For |
| :--- | :--- | :--- | :--- |
| `ai-triage` | 512px long edge (q72) | ~25–40 KB | Fast culling, pick/reject, rating |
| `ai-edit` | 1024px long edge (q80) | ~65–110 KB | Exposure, WB, tone, color, crop/straighten |
| `ai-detail` | 1024px overview + 1:1 512px focus/center crop (q82) | ~130–180 KB | High-ISO noise inspection, sharpness verification |

## 2. Recommended Multimodal Agent Loop

### Step A: Single-Call Context Bundle (`neb ai-context`)
Fetch EXIF metadata, current `EditRecipe`, focus point, quantitative tone/noise metrics (`analysis` + rich `optical`: OKLab percentiles, LSD horizon angle + confidence, FFCC WB estimate, HH1 MAD noise, matched Lensfun profile), and sRGB proxy JPEG(s) in one command:
```bash
neb ai-context --id <asset_id> --profile ai-edit --out-dir ./tmp-ai
```

### Step A2: Built-in Zero-Bloat Intelligent Auto-Edit (`neb auto` / `edit.batch_auto`)
Generate or commit Lumen's deterministic optical baseline (LSD auto-level, FFCC auto-WB, OKLab tone/color, MAD auto-denoise, Lensfun optics):
```bash
# Dry-run without mutating catalog
neb auto --id <asset_id> --actions all --style natural --strength 80 --dry-run

# Atomic per-photo batch auto-optimization (undoable via edit.batch_undo)
neb run edit.batch_auto --json '{"ids":["<id1>","<id2>"],"style":"natural","strength":80,"source":"ai"}'
```

### Step B: Batch Culling via Contact Sheet (`neb contact-sheet`)
Inspect up to 16 photos in a single numbered grid JPEG (`#1`..`#16`) plus JSON manifest:
```bash
neb contact-sheet --ids <id1>,<id2>,<id3>,<id4> --tile 384 --out ./tmp-ai/sheet.jpg
```

### Step C: Sandbox Preview & Visual Verification (`--recipe` + `--compare-before`)
Test a proposed `EditRecipe` **without mutating the catalog** and render a Before | After side-by-side verification sprite:
```bash
neb preview --id <asset_id> --profile ai-edit \
  --recipe '{"tone":{"exposure":0.6,"highlights":-35,"shadows":25},"wb":{"mode":"custom","temp":5850,"tint":4}}' \
  --compare-before --out ./tmp-ai/verify.jpg
```

### Step D: Commit Non-Destructive Edit (`edit.set` / `edit.batch_apply`)
```bash
# Single photo (JSON merge patch — preserves untouched sections)
neb run edit.set --json '{"id":"<asset_id>","patch":{"tone":{"exposure":0.6,"highlights":-35,"shadows":25}}}'

# Batch apply (atomic transaction with undoable batch_id)
neb run edit.batch_apply --json '{"ids":["<id1>","<id2>"],"patch":{"color":{"vibrance":18}},"label":"AI 暖调润色","source":"ai"}'

# Atomic rollback of any batch
neb run edit.batch_undo --json '{"batch_id":"<batch_id>"}'
```

## 3. Safety Rails
- Always create a snapshot (`edit.snapshot.create` with `"source":"ai"`) or inspect `batch_id` before large automated adjustments.
- `edit.set` validates all ranges (`exposure: -5..5`, `angle: -45..45`, `temp: 2000..20000`, etc.) and rejects video assets safely.
- Use `neb stdio` for high-throughput persistent sessions over newline-delimited JSON without per-command process startup overhead.
