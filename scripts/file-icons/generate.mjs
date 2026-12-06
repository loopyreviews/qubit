#!/usr/bin/env node
// Builds Qubit's file and folder icon table from the file-icons Atom package
// (https://github.com/file-icons/atom, MIT), so the SFTP browser and editor tabs show the same
// icons Atom's tree view does.
//
//   node scripts/file-icons/generate.mjs <file-icons/atom checkout> <octicons 4.4.0 package> \
//       <available.json> <out.rs> <codepoints.json>
//
// available.json lists the codepoints each font really has; rules naming a glyph their font lacks
// are left out, so those files fall through to the next rule (or the app's default icon).
//
// Reads three things from the package:
// - lib/icons/.icondb.js: the compiled icon database (pure data), evaluated in an empty VM
//   context so it can't reach anything.
// - styles/icons.less: each icon class's font, codepoint, size and nudge.
// - styles/colours.less: the base16 palette and its Less tweaks per light/dark theme.
// Atom's own `icon-*` classes (Octicons 4, which Atom bundles) come from the octicons package.
// Writes the Rust table and, per font, the codepoints used (scripts/file-icons/update.sh subsets
// the fonts to them).

import fs from "node:fs";
import path from "node:path";
import vm from "node:vm";

const [atom, octicons, availableJson, outRs, outJson] = process.argv.slice(2);
if (!atom || !octicons || !availableJson || !outRs || !outJson) {
	console.error("usage: generate.mjs <file-icons/atom dir> <octicons dir> <available.json> <out.rs> <codepoints.json>");
	process.exit(2);
}

// --- The database -----------------------------------------------------------------------------
const src = fs.readFileSync(path.join(atom, "lib/icons/.icondb.js"), "utf8");
const sandbox = { module: { exports: null } };
vm.runInNewContext(src, sandbox, { timeout: 2000 });
const [dirTable, fileTable] = sandbox.module.exports;

// --- Glyphs -----------------------------------------------------------------------------------
const FONTS = {
	fi: { name: "file-icons", size: 15, top: 0 },
	fa: { name: "fontawesome", size: 13, top: 0 },
	mf: { name: "mfizz", size: 14, top: 0 },
	devicons: { name: "devopicons", size: 16, top: 3 },
	octicons: { name: "octicons", size: 16, top: 1 },
};
const less = fs.readFileSync(path.join(atom, "styles/icons.less"), "utf8");
const glyphs = new Map();
const lineRe = /^\.([A-Za-z0-9_-]+-icon):before\s*\{\s*\.(fi|fa|mf|devicons|octicons);\s*content:\s*"([^"]*)";(.*)\}\s*$/;
for (const line of less.split("\n")) {
	const m = lineRe.exec(line.trim());
	if (!m) continue;
	const [, cls, font, content, rest] = m;
	let { size, top } = FONTS[font];
	// Later declarations win, as in CSS; `.test-file` is a mixin of its own.
	for (const d of rest.matchAll(/(\.test-file|font-size:\s*([\d.]+)px|top:\s*(-?[\d.]+)(?:px)?)/g)) {
		if (d[1] === ".test-file") [size, top] = [17, 3];
		else if (d[2]) size = +d[2];
		else if (d[3] !== undefined) top = +d[3];
	}
	const cp = content.startsWith("\\") ? parseInt(content.slice(1), 16) : content.codePointAt(0);
	glyphs.set(cls, { font, cp, size, top });
}

// Atom's built-in `icon-<name>` classes: the Octicons font at Atom's 16px.
const octCss = fs.readFileSync(path.join(octicons, "build/font/octicons.css"), "utf8");
for (const m of octCss.matchAll(/\.octicon-([a-z0-9-]+):before\s*\{\s*content:\s*"\\([0-9a-f]+)"/g))
	if (!glyphs.has(`icon-${m[1]}`)) glyphs.set(`icon-${m[1]}`, { font: "octicons", cp: parseInt(m[2], 16), size: 16, top: 1 });

// --- Colours ----------------------------------------------------------------------------------
// Less colour maths (HSL, absolute percentage steps), matching styles/colours.less + mixins.less.
function hexToHsl(hex) {
	const n = parseInt(hex.slice(1), 16);
	const [r, g, b] = [(n >> 16) & 255, (n >> 8) & 255, n & 255].map((v) => v / 255);
	const max = Math.max(r, g, b), min = Math.min(r, g, b), l = (max + min) / 2;
	if (max === min) return [0, 0, l];
	const d = max - min;
	const s = l > 0.5 ? d / (2 - max - min) : d / (max + min);
	const h = max === r ? (g - b) / d + (g < b ? 6 : 0) : max === g ? (b - r) / d + 2 : (r - g) / d + 4;
	return [h / 6, s, l];
}
function hslToHex([h, s, l]) {
	const f = (p, q, t) => {
		if (t < 0) t += 1;
		if (t > 1) t -= 1;
		if (t < 1 / 6) return p + (q - p) * 6 * t;
		if (t < 1 / 2) return q;
		if (t < 2 / 3) return p + (q - p) * (2 / 3 - t) * 6;
		return p;
	};
	let r, g, b;
	if (s === 0) r = g = b = l;
	else {
		const q = l < 0.5 ? l * (1 + s) : l + s - l * s, p = 2 * l - q;
		[r, g, b] = [f(p, q, h + 1 / 3), f(p, q, h), f(p, q, h - 1 / 3)];
	}
	return [r, g, b].map((v) => Math.round(v * 255)).reduce((a, v) => (a << 8) | v, 0);
}
const clamp = (v) => Math.min(1, Math.max(0, v));
const lighten = (hsl, a) => [hsl[0], hsl[1], clamp(hsl[2] + a)];
const saturate = (hsl, a) => [hsl[0], clamp(hsl[1] + a), hsl[2]];

const base = {};
const colours = fs.readFileSync(path.join(atom, "styles/colours.less"), "utf8");
for (const m of colours.matchAll(/^@(red|green|yellow|blue|maroon|purple|orange|cyan|pink|grey):\s*(#[0-9a-f]{6});/gim))
	base[m[1]] = hexToHsl(m[2]);
const tone = 0.15;
const shade = (name) => {
	const [, step, hue] = /^(light|medium|dark)-(\w+)$/.exec(name);
	const c = base[hue];
	return step === "light" ? lighten(c, tone) : step === "dark" ? lighten(c, -tone) : c;
};
// What each class resolves to on a dark and on a light theme.
const palette = [];
for (const m of colours.matchAll(/^\.((?:light|medium|dark)-\w+):before\s*\{\s*(.*?)\s*\}/gm)) {
	const [, name, rule] = m;
	const c = shade(name);
	let dark = c, light = c;
	const mix = /\.(brighten-if-needed|brighten-grey-if-needed|darken-if-needed)\(@[\w-]+,\s*(\d+)%\)/.exec(rule);
	if (mix) {
		const a = +mix[2] / 100;
		if (mix[1] === "brighten-if-needed") dark = saturate(lighten(c, a), a);
		else if (mix[1] === "brighten-grey-if-needed") dark = lighten(c, a);
		else light = lighten(c, -a);
	}
	palette.push({ name, dark: hslToHex(dark), light: hslToHex(light) });
}
const colourIx = (name) => {
	if (name == null) return 255;
	const i = palette.findIndex((p) => p.name === name);
	if (i < 0) throw new Error(`unknown colour ${name}`);
	return i;
};

// --- Rust -------------------------------------------------------------------------------------
const glyphList = [];
const glyphIx = new Map();
const used = {};
const missing = new Set();
const absent = new Set();
const available = Object.fromEntries(
	Object.entries(JSON.parse(fs.readFileSync(availableJson, "utf8"))).map(([k, v]) => [k, new Set(v)]),
);
function glyphFor(cls) {
	if (glyphIx.has(cls)) return glyphIx.get(cls);
	const g = glyphs.get(cls);
	if (g && !available[FONTS[g.font].name]?.has(g.cp)) {
		absent.add(cls);
		return null;
	}
	if (!g) {
		missing.add(cls);
		return null;
	}
	(used[FONTS[g.font].name] ??= new Set()).add(g.cp);
	glyphIx.set(cls, glyphList.length);
	glyphList.push(g);
	return glyphIx.get(cls);
}
// JS regex source → Rust (fancy-regex) pattern.
function pattern(re) {
	let s = re.source.replace(/\\\//g, "/");
	if (re.flags.includes("i")) s = "(?i)" + s;
	return s;
}
const rustStr = (s) => "r#\"" + s + "\"#";
const fontEnum = { fi: "FileIcons", fa: "FontAwesome", mf: "Mfizz", devicons: "Devicons", octicons: "Octicons" };
function table(name, [icons, indexes]) {
	const byPath = new Set(indexes[2]);
	const rows = [];
	icons.forEach((icon, i) => {
		const [cls, colour, match, , matchPath] = icon;
		const g = glyphFor(cls);
		if (g == null) return;
		const [c0, c1] = colour ?? [null, null];
		rows.push(`    Def { glyph: ${g}, colour: [${colourIx(c0)}, ${colourIx(c1 ?? c0)}], path: ${byPath.has(i) || !!matchPath}, re: ${rustStr(pattern(match))} },`);
	});
	return `pub(super) static ${name}: &[Def] = &[\n${rows.join("\n")}\n];\n`;
}
const dirs = table("DIRS", dirTable);
const files = table("FILES", fileTable);
if (absent.size) console.warn(`left out ${absent.size} icons whose font lacks the glyph: ${[...absent].join(", ")}`);
if (missing.size) console.warn(`no glyph for ${missing.size} icon classes: ${[...missing].join(", ")}`);

const pkg = JSON.parse(fs.readFileSync(path.join(atom, "package.json"), "utf8"));
const out = `// Generated by scripts/file-icons/generate.mjs from file-icons/atom ${pkg.version}. Do not edit.
// Icons and data © John Gardner and contributors, MIT; see assets/fonts/file-icons/LICENSES.md.

use super::{Def, Font, Glyph};

/// Theme colours per class, as 0xRRGGBB: [on a dark theme, on a light theme].
pub(super) static PALETTE: &[[u32; 2]] = &[
${palette.map((p) => `    [0x${p.dark.toString(16).padStart(6, "0")}, 0x${p.light.toString(16).padStart(6, "0")}], // ${p.name}`).join("\n")}
];

pub(super) static GLYPHS: &[Glyph] = &[
${glyphList.map((g) => `    Glyph { font: Font::${fontEnum[g.font]}, ch: '\\u{${g.cp.toString(16)}}', size: ${g.size.toFixed(1)}, top: ${g.top.toFixed(1)} },`).join("\n")}
];

${dirs}
${files}`;
fs.writeFileSync(outRs, out);
fs.writeFileSync(outJson, JSON.stringify(Object.fromEntries(Object.entries(used).map(([k, v]) => [k, [...v].sort((a, b) => a - b)])), null, 1));
console.log(`${glyphList.length} glyphs, ${palette.length} colours, ${dirTable[0].length} folder and ${fileTable[0].length} file rules`);
