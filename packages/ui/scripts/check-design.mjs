// Design-rule check for CSS outside the design system.
// Colours, shadows, weights, pixel font sizes, gradients, blur and glass belong in src/ui/ and tokens.css.
// Layout-property transitions are banned everywhere outside src/ui/ (AGENTS.md, UI rule 6).
// Spacing outside src/ui/ uses --nl-s-* tokens (AGENTS.md, UI rule 2).
import { readFileSync, readdirSync, statSync } from 'node:fs';
import { join, relative, sep } from 'node:path';
import { fileURLToPath } from 'node:url';

const NAMED_COLORS =
  /^(white|black|red|green|blue|gray|grey|silver|yellow|orange|purple|pink|brown|navy|teal|aqua|lime|maroon|olive|fuchsia)$/i;

// Animating these forces layout on every frame; WebView grids drop frames. Use transform/opacity.
const LAYOUT_TRANSITION =
  /(^|[\s,])(all|width|height|min-width|min-height|max-width|max-height|top|left|right|bottom|inset|margin(-[a-z]+)?|padding(-[a-z]+)?|grid-template-[a-z]+|flex-basis)(?=[\s,]|$)/i;

/** Splits a comma-separated value at top level (not inside parentheses). */
function layers(value) {
  const out = [];
  let depth = 0;
  let current = '';
  for (const char of value) {
    if (char === '(') depth++;
    if (char === ')') depth--;
    if (char === ',' && depth === 0) {
      out.push(current.trim());
      current = '';
    } else current += char;
  }
  if (current.trim()) out.push(current.trim());
  return out;
}

/** The rules a single declaration breaks. Values are judged; selectors never are. */
function judge(property, value) {
  const found = [];
  const prop = property.toLowerCase();
  const v = value.trim();
  if (/#[0-9a-f]{3,8}\b/i.test(v)) found.push('hex-color');
  if (/\b(rgb|rgba|hsl|hsla|color-mix)\s*\(/i.test(v)) found.push('rgb-color');
  if (/^(color|background|background-color|border(-[a-z]+)?-color|border|outline|outline-color|fill|stroke|text-decoration-color)$/.test(prop))
    for (const word of v.split(/[\s,]+/)) if (NAMED_COLORS.test(word)) {
      found.push('named-color');
      break;
    }
  if (prop === 'box-shadow' && !/^none$/i.test(v)) {
    // Only rings drawn inside the box are allowed; any outer layer is a shadow.
    if (layers(v).some((layer) => !/\binset\b/i.test(layer))) found.push('shadow');
  }
  if (prop === 'text-shadow' && !/^none$/i.test(v)) found.push('shadow');
  if (/\bdrop-shadow\s*\(/i.test(v)) found.push('shadow');
  const weight = prop === 'font-weight' ? v : prop === 'font' ? (v.match(/^(?:italic\s+|normal\s+)?(\d{3}|bold|bolder|lighter)\b/i)?.[1] ?? '') : '';
  if (weight && !/^(400|500|normal|inherit|initial|unset)$/i.test(weight) && !/^var\(/.test(weight))
    found.push('font-weight');
  const size = prop === 'font-size' ? v : prop === 'font' ? v : '';
  if (size && /(^|\s|\/)\d+(\.\d+)?px\b/.test(prop === 'font' ? v.replace(/\/\s*[\d.]+(px)?/, '') : v))
    found.push('font-size-px');
  if (/(linear|radial|conic)-gradient\s*\(/i.test(v)) found.push('gradient');
  if (/\bblur\s*\(/i.test(v)) found.push('blur');
  // Spacing sits on the 4px grid through --nl-s-* tokens; 1-2px hairlines and calc() pass.
  if (/^(gap|row-gap|column-gap|padding|margin)(-[a-z-]+)?$/.test(prop) && !/calc\(/i.test(v))
    if (v.split(/\s+/).some((part) => /^-?(\d+(\.\d+)?)px$/.test(part) && Math.abs(parseFloat(part)) > 2))
      found.push('spacing-px');
  if (/^(-webkit-)?backdrop-filter$/.test(prop) && !/^none$/i.test(v)) found.push('glass');
  if (/^(transition|transition-property)$/.test(prop) && LAYOUT_TRANSITION.test(v))
    found.push('layout-transition');
  return found;
}

const exempt = (path) => {
  const normal = path.split(sep).join('/');
  return /(^|\/)src\/ui\//.test(normal) || /(^|\/)src\/tokens\.css$/.test(normal);
};

/**
 * Returns the broken rules for each declaration, with its line. Comments are stripped first
 * (keeping line numbers). A box-shadow used as a mask is allowed on the line after a
 * `/* design: mask *\/` comment; a layout transition on a single bounded element (a progress
 * fill, never a grid item) is allowed on the line after `/* design: bounded *\/`.
 */
export function checkCss(path, text) {
  if (exempt(path)) return [];
  const masked = new Set();
  const bounded = new Set();
  text.split('\n').forEach((line, index) => {
    if (/\/\*\s*design:\s*mask\s*\*\//.test(line)) masked.add(index + 2);
    if (/\/\*\s*design:\s*bounded\s*\*\//.test(line)) bounded.add(index + 2);
  });
  const stripped = text.replace(/\/\*[\s\S]*?\*\//g, (comment) => comment.replace(/[^\n]/g, ' '));
  const findings = [];
  const declaration = /([a-z-]+)\s*:\s*([^;{}]+)/gi;
  // Declarations live inside braces; strip selectors by only scanning brace bodies.
  let depth = 0;
  let line = 1;
  let body = '';
  let bodyStart = 1;
  const flush = () => {
    let offset = 0;
    const lines = body.split('\n');
    lines.forEach((text, index) => {
      for (const match of text.matchAll(declaration)) {
        const at = bodyStart + index;
        for (const rule of judge(match[1], match[2])) {
          if (rule === 'shadow' && masked.has(at)) continue;
          if (rule === 'layout-transition' && bounded.has(at)) continue;
          findings.push({ line: at, rule, snippet: `${match[1]}: ${match[2].trim()}` });
        }
      }
      offset += text.length + 1;
    });
    body = '';
  };
  for (const char of stripped) {
    if (char === '{') {
      depth++;
      body = '';
      bodyStart = line;
    } else if (char === '}') {
      flush();
      depth = Math.max(0, depth - 1);
    } else if (depth > 0) body += char;
    if (char === '\n') line++;
  }
  return findings;
}

/**
 * Flags raw native `<select>` or `<input type="range">` controls outside `src/ui/`.
 * All dropdowns and sliders must go through the design-system primitives (`Select`, `Slider`, `ParameterSlider`).
 */
export function checkTsx(path, text) {
  if (exempt(path)) return [];
  const findings = [];
  const lines = text.split('\n');
  lines.forEach((lineText, idx) => {
    if (/<select(?:\s|>|$)/.test(lineText)) {
      findings.push({ line: idx + 1, rule: 'raw-select', snippet: lineText.trim() });
    }
    if (/type\s*=\s*['"]range['"]/.test(lineText)) {
      findings.push({ line: idx + 1, rule: 'raw-range', snippet: lineText.trim() });
    }
  });
  return findings;
}

function walk(dir, ext, out = []) {
  for (const name of readdirSync(dir)) {
    const full = join(dir, name);
    if (statSync(full).isDirectory()) walk(full, ext, out);
    else if (name.endsWith(ext)) out.push(full);
  }
  return out;
}

/** Extracts all `--nl-*` token definitions from `src/tokens.css`. */
export function collectDefinedTokens(tokensCss) {
  const tokens = new Set();
  for (const match of tokensCss.matchAll(/(--nl-[a-z0-9-]+)\s*:/gi)) {
    tokens.add(match[1]);
  }
  return tokens;
}

/** Checks that every `var(--nl-*)` referenced in CSS exists in `src/tokens.css`. */
export function checkUndefinedTokens(path, text, definedTokens) {
  if (!definedTokens || definedTokens.size === 0) return [];
  const stripped = text.replace(/\/\*[\s\S]*?\*\//g, (comment) => comment.replace(/[^\n]/g, ' '));
  const findings = [];
  stripped.split('\n').forEach((lineText, idx) => {
    for (const match of lineText.matchAll(/var\(\s*(--nl-[a-z0-9-]+)\s*([,)])/gi)) {
      const token = match[1];
      const hasFallback = match[2] === ',';
      if (!hasFallback && !definedTokens.has(token)) {
        findings.push({
          line: idx + 1,
          rule: 'undefined-token',
          snippet: `var(${token}) is not defined in src/tokens.css`,
        });
      }
    }
  });
  return findings;
}

if (process.argv[1] && fileURLToPath(import.meta.url) === process.argv[1]) {
  const root = fileURLToPath(new URL('..', import.meta.url));
  const allow = new Set(
    JSON.parse(readFileSync(new URL('./design-allowlist.json', import.meta.url), 'utf8')),
  );
  const definedTokens = collectDefinedTokens(
    readFileSync(join(root, 'src', 'tokens.css'), 'utf8'),
  );
  let failed = 0;
  for (const file of walk(join(root, 'src'), '.css')) {
    const path = relative(root, file).split(sep).join('/');
    const cssText = readFileSync(file, 'utf8');
    for (const finding of checkUndefinedTokens(path, cssText, definedTokens)) {
      failed++;
      console.error(`${path}:${finding.line}  ${finding.rule}  ${finding.snippet}`);
    }
    if (allow.has(path)) continue;
    for (const finding of checkCss(path, cssText)) {
      failed++;
      console.error(`${path}:${finding.line}  ${finding.rule}  ${finding.snippet}`);
    }
  }
  for (const file of walk(join(root, 'src'), '.tsx')) {
    const path = relative(root, file).split(sep).join('/');
    if (allow.has(path)) continue;
    for (const finding of checkTsx(path, readFileSync(file, 'utf8'))) {
      failed++;
      console.error(`${path}:${finding.line}  ${finding.rule}  ${finding.snippet}`);
    }
  }
  if (failed) {
    console.error(
      `\ndesign check: ${failed} finding(s). Use tokens from src/tokens.css or a src/ui component.`,
    );
    process.exit(1);
  }
  console.log(`design check: clean (${allow.size} legacy file(s) still allowlisted)`);
}
