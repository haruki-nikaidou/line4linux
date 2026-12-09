# UI palette in OKLCH

**Summary.** The owner wants to edit the UI palette in **OKLCH** (`oklch(L C H)`). That makes lightness and chroma
perceptually even, so the owner can change a hue without breaking contrast. gpui-ce 0.3.0 does not parse `oklch()`
strings, but it already depends on `palette 0.7`. It exposes `gpui::oklcha()` (which returns `palette::Oklcha`),
interpolates gradients in Oklab by default, and its style setters accept any `palette` color that converts into `Hsla`.

That last conversion **clamps instead of gamut-mapping**, so out-of-gamut OKLCH values can shift badly. The
recommended design has five parts:

1. Store tokens as `oklch(...)` strings in a TOML file.
2. Parse them with a small in-house parser.
3. Convert them with the exact Ottosson / CSS Color 4 math.
4. **Gamut-map them with the CSS Color 4 algorithm**, then hand `gpui::Rgba` to gpui.
5. Hot-reload the file and check contrast at load time.

§5 gives the light/dark semantic palette that `app/line-gui/src/theme/` ships, with computed sRGB hex values and
WCAG 2.x / APCA contrast. Its accent sits at hue 160 with lower chroma, away from LINE green `#06C755` =
`oklch(0.7245 0.2053 148.63)` (owner decision 2026-12-08). It is a **starting point**, not a final design.

> **Status / confidence** (observed 2026-12-03)
> - Math and gamut mapping follow CSS Color Module Level 4, **W3C Candidate Recommendation Draft, 1 December 2026**
>   (<https://www.w3.org/TR/css-color-4/>), and Björn Ottosson's Oklab post (published 2020-12-23, matrices updated
>   2021-01-25).
> - gpui-ce facts were checked against the **gpui-ce 0.3.0** and **gpui_ce_components 0.3.0** crate sources (see
>   [gpui-ce.md](gpui-ce.md) for version details).
> - All hex values and contrast numbers in §5 were **computed by this author** with the formulas in §2–§3 (double
>   precision, 8-bit rounding). They were not measured on screen, so recompute them in a unit test (§7) before relying
>   on them.
> - The palette is a **starting point**. Design review and owner taste are expected to change it. The accent tokens
>   were re-derived on 2026-12-08 and every §5 number was recomputed then; the `line-gui` unit tests check them.

---

## 1. OKLCH and Oklab in one paragraph

Oklab is a perceptual color space with three coordinates:

- **L** is perceived lightness, from 0 (black) to 1 (white).
- **a** runs from green to red.
- **b** runs from blue to yellow.

It was designed to predict lightness, chroma and hue uniformly while staying cheap to compute
([Ottosson, "A perceptual color space for image processing"](https://bottosson.github.io/posts/oklab/)). OKLCH is
its polar form:

- **L** is the same lightness.
- **C** = √(a² + b²) is chroma. It is about 0 to 0.37 within sRGB, and CSS maps 100% to 0.4.
- **H** = atan2(b, a) is the hue in degrees.

CSS Color 4 defines `oklch(L C H [/ A])`. **L** accepts 0–1 or 0–100%. **C** accepts a number or a percentage, where
100% = 0.4. **H** is a `<hue>` in degrees. When C ≤ 0.000004 the hue is "powerless" (it has no effect)
([CSS Color 4 §9.4](https://www.w3.org/TR/css-color-4/#specifying-oklab-oklch)).

Practical consequences for theming:

- Equal **L** means about the same perceived brightness across hues, which plain HSL does not give.
- **Contrast** therefore depends mostly on ΔL. Text/background pairs with ΔL ≥ ~0.55 tend to pass WCAG AA in
  §5 **[INFERENCE from the computed table, not a rule]**.
- The **sRGB gamut is irregular** in OKLCH. The maximum C depends on both L and H (greens and yellows reach high C
  at high L, blues at low L). An editable palette therefore **must** handle out-of-gamut values (§3).

## 2. Exact conversion math

### 2.1 OKLCH → Oklab

From [CSS Color 4 §9.6](https://www.w3.org/TR/css-color-4/#lch-to-lab):

```
a = C · cos(H · π/180)
b = C · sin(H · π/180)
(L stays as is)
```

### 2.2 Oklab → linear sRGB

These are Ottosson's updated matrices (2021-01-25), published as public domain / MIT
([Oklab post, "Converting from linear sRGB to Oklab"](https://bottosson.github.io/posts/oklab/#converting-from-linear-srgb-to-oklab)).
The same coefficients appear in gpui_ce_components'
[`theme/color.rs` L113-L137](https://docs.rs/crate/gpui_ce_components/0.3.0/source/src/theme/color.rs#113-137):

```
l_ = L + 0.3963377774·a + 0.2158037573·b
m_ = L − 0.1055613458·a − 0.0638541728·b
s_ = L − 0.0894841775·a − 1.2914855480·b

l = l_³ ;  m = m_³ ;  s = s_³

R_lin = +4.0767416621·l − 3.3077115913·m + 0.2309699292·s
G_lin = −1.2684380046·l + 2.6097574011·m − 0.3413193965·s
B_lin = −0.0041960863·l − 0.7034186147·m + 1.7076147010·s
```

CSS Color 4 goes through XYZ-D65 with higher-precision matrices instead
([§10.11](https://www.w3.org/TR/css-color-4/#oklab-lab-to-predefined),
[sample code](https://www.w3.org/TR/css-color-4/#color-conversion-code)). The results agree to about 1e-4, which is
invisible after 8-bit quantization. Ottosson notes: "The values only differ after the first three decimals".

### 2.3 Linear sRGB → sRGB (gamma encode)

The sRGB transfer function, as in [CSS Color 4 §10.2](https://www.w3.org/TR/css-color-4/#predefined-sRGB), applied
per channel (sign-preserving for negative values):

```
encode(x) = 12.92·x                         if |x| ≤ 0.0031308
          = sign(x)·(1.055·|x|^(1/2.4) − 0.055)   otherwise
decode(v) = v / 12.92                        if |v| ≤ 0.04045
          = sign(v)·((|v| + 0.055)/1.055)^2.4      otherwise
```

### 2.4 Inverse (sRGB → OKLCH), for importing hex colors

Decode each channel to linear first. Then apply:

```
l = 0.4122214708·R + 0.5363325363·G + 0.0514459929·B
m = 0.2119034982·R + 0.6806995451·G + 0.1073969566·B
s = 0.0883024619·R + 0.2817188376·G + 0.6299787005·B
l_ = cbrt(l) ; m_ = cbrt(m) ; s_ = cbrt(s)
L = 0.2104542553·l_ + 0.7936177850·m_ − 0.0040720468·s_
a = 1.9779984951·l_ − 2.4285922050·m_ + 0.4505937099·s_
b = 0.0259040371·l_ + 0.7827717662·m_ − 0.8086757660·s_
C = √(a²+b²) ; H = atan2(b, a)·180/π  (mod 360)
```

### 2.5 Worked example: LINE green

The LINE Design System defines LINE Green as `#06C755`. The separate "Green for Android" is `#4CC764`
([LINE Color Guide](https://designsystem.line.me/LDSM/foundation/color/line-color-guide-ex-en)). The LINE brand
guideline also lists `#06C755` (RGB 6/199/85) as "LINE Forest Green"
([LINE Brand Logo Guideline v5, Oct 2025, p.15](https://vos.line-scdn.net/lbstw-static/images/uploads/download_files/feb27312b2deaea19feaa468ab151088/25_1001_LINE%E5%95%86%E6%A8%99guide_external_ver5.pdf)).

| Step | Value |
|---|---|
| sRGB → OKLCH (§2.4) | `oklch(0.7245 0.2053 148.63)` |
| §2.1 Oklab | L 0.7245, a −0.175290, b 0.106872 |
| §2.2 l_ m_ s_ | 0.678089, 0.736180, 0.602163 |
| cubed l m s | 0.311789, 0.398980, 0.218344 |
| linear sRGB | 0.001802, 0.571232, 0.090889 |
| §2.3 encoded | 0.023279, 0.780457, 0.333418 → ×255 = 5.94, 199.02, 85.02 |
| 8-bit | **`#06C755`** (round trip exact) |

---

## 3. Gamut mapping (CSS Color 4)

### 3.1 Why it matters here

Any edited `oklch()` value can fall outside sRGB, so some R/G/B channel ends up < 0 or > 1. Three ways to fix it:

| Method | What it does | Problem |
|---|---|---|
| Per-channel clip in gamma space | `clamp(0,1)` on each R′G′B′ | Shifts hue and lightness. CSS Color 4 calls it "the simplest and least acceptable method" ([§14.1.1](https://www.w3.org/TR/css-color-4/#GM-clip)). This is what gpui_ce_components' `oklch()` helper does ([theme/color.rs L130-L136, L140-L154](https://docs.rs/crate/gpui_ce_components/0.3.0/source/src/theme/color.rs#130-154)) |
| palette `IntoColor<Hsla>` (what gpui's `.bg()`/`.text_color()` use) | Converts without clamping, then **clamps in the target space** (HSL) ([palette 0.7.7 `from_into_color.rs` L40-L60](https://docs.rs/crate/palette/0.7.7/source/src/convert/from_into_color.rs#40-60)) | For far out-of-gamut input, HSL S/L clamping can change **lightness** drastically **[INFERENCE, example below]** |
| **CSS Color 4 binary search with local MINDE** | Keeps L and H and reduces C until the color is in gamut, or until clipping is within 1 JND | Iterative (~15 steps). Do it once per token at theme load, which is negligible |

Worked example (computed). Requested `oklch(0.70 0.30 150)`. Its gamma-encoded sRGB is (−0.453, 0.797, −0.084), so it
is out of gamut:

| Method | Result | Back to OKLCH |
|---|---|---|
| Per-channel clip | `#00CB00` | `oklch(0.730 0.248 142.5)`, hue shifted 7.5° |
| HSL clamp (S 3.63 → 1, L kept at 0.172) | `#00581A` | `oklch(0.400 0.120 146.5)`, **lightness collapses** |
| **CSS gamut map** | **`#00C248`** | `oklch(0.709 0.210 147.1)`, L and H nearly preserved |

**Rule for line4linux:** gamut-map every token to sRGB ourselves, then give gpui an in-gamut `gpui::Rgba`. Never
pass raw `Oklch`/`Oklcha` values with C near the gamut edge into gpui setters.

### 3.2 Algorithm (CSS Color 4 §14.2.2, sRGB destination)

Source: [CSS Color 4 §14.2 "CSS Gamut Mapping to an RGB Destination"](https://www.w3.org/TR/css-color-4/#css-gamut-mapping)
and [§14.2.2 pseudocode](https://www.w3.org/TR/css-color-4/#pseudo-binsearch). The parameters are JND = 0.02 and
ε = 0.0001. The color difference is **ΔEOK**, the Euclidean distance in Oklab
([§20.3](https://www.w3.org/TR/css-color-4/#color-difference-OK)). The Rust-flavoured transcription below is ours:

```rust
const JND: f64 = 0.02;
const EPS: f64 = 0.0001;

fn gamut_map_srgb(l: f64, c: f64, h: f64) -> [f64; 3] {             // returns gamma-encoded sRGB 0..=1
    if l >= 1.0 { return [1.0; 3]; }                                  // CSS: L ≥ 100% → white
    if l <= 0.0 { return [0.0; 3]; }                                  //      L ≤ 0%   → black
    let in_gamut = |rgb: [f64; 3]| rgb.iter().all(|v| (-1e-6..=1.0 + 1e-6).contains(v));
    let clip = |rgb: [f64; 3]| rgb.map(|v| v.clamp(0.0, 1.0));
    let delta_eok = |x: [f64; 3], y: [f64; 3]| dist(srgb_to_oklab(x), srgb_to_oklab(y));

    let mut current = oklch_to_srgb(l, c, h);                         // §2.1–2.3, unclamped
    if in_gamut(current) { return current; }
    let mut clipped = clip(current);
    if delta_eok(clipped, current) < JND { return clipped; }

    let (mut min, mut max, mut min_in_gamut) = (0.0, c, true);
    while max - min > EPS {
        let chroma = (min + max) / 2.0;
        current = oklch_to_srgb(l, chroma, h);
        if min_in_gamut && in_gamut(current) { min = chroma; continue; }
        clipped = clip(current);
        let e = delta_eok(clipped, current);
        if e < JND {
            if JND - e < EPS { return clipped; }
            min_in_gamut = false;
            min = chroma;
        } else {
            max = chroma;
        }
    }
    clipped
}
```

CSS also allows the "EdgeSeeker" (LUT) and "Ray Trace" algorithms. All three aim at constant-lightness,
constant-hue chroma reduction ([§14.2](https://www.w3.org/TR/css-color-4/#css-gamut-mapping)). Binary search is the
simplest to get right and is plenty fast for a few dozen tokens. Ottosson's
["sRGB gamut clipping"](https://bottosson.github.io/posts/gamutclipping/) post (2021-01-25) gives closed-form
alternatives if per-pixel speed is ever needed. We don't need that.

---

## 4. What gpui-ce and gpui-component support natively

| Capability | gpui-ce 0.3.0 | gpui_ce_components 0.3.0 |
|---|---|---|
| Color types | `gpui::Rgba` and `gpui::Hsla` **are** `palette::rgb::Rgba` / `palette::Hsla` re-exports ([color.rs L6-L7](https://docs.rs/crate/gpui-ce/0.3.0/source/src/color.rs#6-7)) | all theme fields are `Hsla` ([theme_color.rs L61-L347](https://docs.rs/crate/gpui_ce_components/0.3.0/source/src/theme/theme_color.rs#61-347)) |
| OKLCH constructor | `gpui::oklcha(l, c, h_deg, a) -> palette::Oklcha` (no clamping, no gamut mapping) ([color.rs L101-L107](https://docs.rs/crate/gpui-ce/0.3.0/source/src/color.rs#101-107)) | `gpui_component::oklch(l, c, h) -> Hsla`, per-channel clip ([theme/color.rs L140-L154](https://docs.rs/crate/gpui_ce_components/0.3.0/source/src/theme/color.rs#140-154)) |
| Accepting palette colors | `bg(F: Into<Fill>)`, where any `T: IntoColor<Hsla>` → `Background`. `text_color(impl IntoColor<Hsla>)` ([styled.rs L875-L931](https://docs.rs/crate/gpui-ce/0.3.0/source/src/styled.rs#875-931); [color.rs L621-L630](https://docs.rs/crate/gpui-ce/0.3.0/source/src/color.rs#621-630)) | n/a |
| Oklab interpolation | `ColorSpace::{Srgb, Oklab}`. `linear_gradient` interpolates in **Oklab by default** ([color.rs L301-L314, L440-L458](https://docs.rs/crate/gpui-ce/0.3.0/source/src/color.rs#301-458)). `impl Lerp for palette::Oklab/Oklaba` for transitions ([lerp.rs L156-L160](https://docs.rs/crate/gpui-ce/0.3.0/source/src/lerp.rs#156-160)) | `Colorize::mix_oklab(other, factor)` ≈ CSS `color-mix(in oklab, …)` ([theme/color.rs L47-L50](https://docs.rs/crate/gpui_ce_components/0.3.0/source/src/theme/color.rs#47-50)) |
| Parse `"oklch(...)"` strings | **No** | **No.** `try_parse_color` accepts `#RRGGBB[AA]` and Tailwind names only ([theme/color.rs L702-L779](https://docs.rs/crate/gpui_ce_components/0.3.0/source/src/theme/color.rs#702-779)). `default-colors.json` contains `"oklch"` strings, but only as reference data copied from shadcn ([L1-L31](https://docs.rs/crate/gpui_ce_components/0.3.0/source/src/theme/default-colors.json#1-31)) |
| Gamut mapping | **No** (palette clamps) | **No** (per-channel clip) |
| Theme hot reload | Globals plus `cx.refresh_windows()` ([app.rs L1529, L3011](https://docs.rs/crate/gpui-ce/0.3.0/source/src/app.rs#1529-3011)) | `ThemeRegistry::watch_dir` for **JSON** themes via `notify` ([registry.rs L98-L110, L186-L220](https://docs.rs/crate/gpui_ce_components/0.3.0/source/src/theme/registry.rs#98-220)) |
| System dark mode | `window.appearance()`, `observe_window_appearance`. On Linux this reads the portal `color-scheme` ([gpui_ce_linux xdg_desktop_portal.rs L119-L190](https://docs.rs/crate/gpui_ce_linux/0.3.0/source/src/linux/xdg_desktop_portal.rs#119-190)) | `Theme::sync_system_appearance` ([theme/mod.rs L354](https://docs.rs/crate/gpui_ce_components/0.3.0/source/src/theme/mod.rs#354)) |

`palette` is **not** re-exported by `gpui` (no `pub use palette` in `gpui.rs`). Naming `palette::Oklch` therefore
needs a direct `palette = "0.7"` dependency. It unifies with gpui's 0.7.x **[INFERENCE: semver-compatible]**. If we
convert in-house to `gpui::Rgba`, which is `Rgba::new(r, g, b, a)` as in
[color.rs L39-L42](https://docs.rs/crate/gpui-ce/0.3.0/source/src/color.rs#39-42), we don't need palette at all.

### 4.1 Rust crates that implement OKLCH (crates.io, 2026-12-03)

| Crate | Version | License | OKLCH | Parses `oklch()` CSS | CSS gamut mapping | Notes |
|---|---|---|---|---|---|---|
| [`palette`](https://crates.io/crates/palette) | 0.7.7 (MSRV 1.71) | MIT OR Apache-2.0 | `Oklch`, `Oklab`, `Okhsl`, `Okhsv` | no | no (clamp only) | **already in our tree via gpui-ce**. Same Ottosson matrices ([oklab.rs L281-L296](https://docs.rs/crate/palette/0.7.7/source/src/oklab.rs#281-296)) |
| [`color`](https://crates.io/crates/color) (linebender) | 0.3.3 (MSRV 1.82) | Apache-2.0 OR MIT | `Oklch`, `Oklab`, `DynamicColor` | **yes** (`parse_color`, [parse.rs L533](https://docs.rs/crate/color/0.3.3/source/src/parse.rs#533)) | no. `clip()` only; conversions "should not do any gamut clipping" ([colorspace.rs L114, L251](https://docs.rs/crate/color/0.3.3/source/src/colorspace.rs#114-251)) | good CSS-syntax parser if we want full CSS color syntax |
| [`csscolorparser`](https://crates.io/crates/csscolorparser) | 0.9.2 (MSRV 1.85) | MIT OR Apache-2.0 | `from_oklcha`, `to_css_oklch` ([color.rs L139, L514](https://docs.rs/crate/csscolorparser/0.9.2/source/src/color.rs#139-519)) | yes | no | lighter alternative to `color` |
| [`oklab`](https://crates.io/crates/oklab) (kornelski) | 1.1.2 | CC-PDDC | Oklab only | no | no | minimal |
| [`okhsl`](https://crates.io/crates/okhsl) | 1.0.3 | MIT | Okhsl/Okhsv | no | no | for an HSL-like picker later |

**Recommendation: in-house.** Write about 120 lines in `app/line-gui/src/theme/color.rs`:

- the parser for `oklch(L C H [/ A])` plus `#hex`;
- the §2 conversions;
- the §3 gamut mapping;
- WCAG and APCA contrast.

It needs **no new dependency** and can be unit-tested against the §2.5 and §5 tables. None of the crates offers
CSS gamut mapping, so we would write that part regardless. If full CSS syntax becomes desirable (`color-mix()`,
relative colors), adopt linebender `color` 0.3 for parsing only.

---

## 5. Semantic palette (as built)

Design intent:

- The neutrals are slightly green-tinted (H 150, C ≤ 0.012) so they harmonize with the accent.
- **No LINE green (owner, 2026-12-08).** Nothing may suggest affiliation with LINE, so `accent*`, `bubble_self` and
  `unread_badge` sit at **H 160–165 with C ≤ 0.15**, away from `#06C755` (H 148.63, C 0.205). The pre-decision
  proposal used the exact LINE green for `accent` and dark `unread_badge`; it is kept only as the §2.5 conversion
  fixture. A unit test keeps every brand token at least 10° of hue away from it.
- Small accent text and white-label buttons use a darker `accent_strong`, because white on `accent` (`#23BA7D`) is
  only **2.50:1** (white on `#06C755` was 2.26:1).
- Contrast targets follow **WCAG 2.2**: 4.5:1 for text (SC 1.4.3), 7:1 for body/message text (SC 1.4.6, AAA),
  and 3:1 for UI component boundaries and focus indicators (SC 1.4.11)
  ([WCAG 2.2](https://www.w3.org/TR/WCAG22/#contrast-minimum); contrast ratio = (L1 + 0.05)/(L2 + 0.05) with
  [relative luminance](https://www.w3.org/TR/WCAG22/#dfn-relative-luminance)).
- **APCA Lc** (0.0.98G constants,
  [apca-w3 `src/apca-w3.js` L148-L172 @ 6c5c066](https://github.com/Myndex/apca-w3/blob/6c5c066cf0c853507930a4239b129283b8e05353/src/apca-w3.js#L148-L172))
  is listed for information only. A positive Lc means dark text on a light background, a negative Lc means light
  text on a dark background.
- Hex values are the result of §3 gamut mapping plus 8-bit rounding. Three light tokens are out of gamut, all within
  one JND, so they are clipped: `selection`, and `accent_strong` = `unread_badge` (linear-light red −0.035).
- The login QR code (`qr_dark` on `qr_light`) is black on white in **both** themes: phone QR scanners commonly fail on
  inverted (light-on-dark) codes **[INFERENCE]**, and the code must scan on the first try.

### 5.1 Light theme

| Token | `oklch(L C H)` | sRGB hex | Role |
|---|---|---|---|
| `bg` | `oklch(0.975 0.004 150)` | `#F5F7F5` | App/timeline background |
| `surface` | `oklch(0.995 0.002 150)` | `#FCFEFD` | Sidebar, panels, composer |
| `surface_raised` | `oklch(1 0 0)` | `#FFFFFF` | Popovers, dialogs, menus (+shadow) |
| `surface_hover` | `oklch(0.945 0.006 150)` | `#EAEEEB` | Hovered/selected row |
| `border` | `oklch(0.9 0.006 150)` | `#DBDFDC` | Hairlines, dividers (decorative) |
| `border_strong` | `oklch(0.64 0.01 150)` | `#888E89` | Input outlines, focusable control edges |
| `text` | `oklch(0.25 0.01 150)` | `#1E231F` | Primary text |
| `text_muted` | `oklch(0.5 0.012 150)` | `#5F6560` | Secondary text, timestamps, 既読 |
| `text_on_accent` | `oklch(0.2 0.03 150)` | `#0C1A0F` | Label on `accent` fill |
| `accent` | `oklch(0.7 0.15 160)` | `#23BA7D` | Accent fills, icons, large buttons |
| `accent_strong` | `oklch(0.52 0.12 160)` | `#007D50` (gamut-mapped) | Accent for small text/icons; primary button fill (label = `accent_text_on_strong`) |
| `accent_text_on_strong` | `oklch(1 0 0)` | `#FFFFFF` | Label on `accent_strong` |
| `bubble_self` | `oklch(0.88 0.08 165)` | `#A5E9CA` | Own message bubble |
| `bubble_self_text` | `oklch(0.22 0.03 150)` | `#101F13` | Text in own bubble |
| `bubble_other` | `oklch(1 0 0)` | `#FFFFFF` | Other party bubble |
| `bubble_other_text` | `oklch(0.25 0.01 150)` | `#1E231F` | Text in other bubble |
| `unread_badge` | `oklch(0.52 0.12 160)` | `#007D50` (gamut-mapped) | Unread count pill |
| `unread_badge_text` | `oklch(1 0 0)` | `#FFFFFF` | Digits in unread pill |
| `danger` | `oklch(0.54 0.2 25)` | `#C9222B` | Errors, destructive (text & fill) |
| `on_danger` | `oklch(1 0 0)` | `#FFFFFF` | Label on `danger` fill |
| `warning` | `oklch(0.8 0.15 80)` | `#F0B135` | Warning fill |
| `on_warning` | `oklch(0.22 0.03 70)` | `#24180A` | Label on `warning` fill |
| `warning_text` | `oklch(0.52 0.11 70)` | `#915C08` | Warning text on surface |
| `success` | `oklch(0.54 0.14 150)` | `#17843F` | Success text/icons |
| `focus_ring` | `oklch(0.56 0.18 255)` | `#0A72DA` | Keyboard focus ring (2px) |
| `selection` | `oklch(0.87 0.07 250)` | `#B2D9FF` (gamut-mapped) | Text selection background |
| `link` | `oklch(0.5 0.16 255)` | `#0961BB` | Hyperlinks |
| `qr_dark` | `oklch(0 0 0)` | `#000000` | Dark modules of the login QR code |
| `qr_light` | `oklch(1 0 0)` | `#FFFFFF` | Light modules and quiet zone of the login QR code |

### 5.2 Dark theme

| Token | `oklch(L C H)` | sRGB hex | Role |
|---|---|---|---|
| `bg` | `oklch(0.18 0.006 150)` | `#101210` | App/timeline background |
| `surface` | `oklch(0.215 0.007 150)` | `#171A18` | Sidebar, panels, composer |
| `surface_raised` | `oklch(0.255 0.008 150)` | `#202421` | Popovers, dialogs, menus (+shadow) |
| `surface_hover` | `oklch(0.285 0.009 150)` | `#272B28` | Hovered/selected row |
| `border` | `oklch(0.33 0.01 150)` | `#323733` | Hairlines, dividers (decorative) |
| `border_strong` | `oklch(0.56 0.012 150)` | `#707771` | Input outlines, focusable control edges |
| `text` | `oklch(0.93 0.006 150)` | `#E5E9E6` | Primary text |
| `text_muted` | `oklch(0.76 0.01 150)` | `#ADB3AE` | Secondary text, timestamps, 既読 |
| `text_on_accent` | `oklch(0.2 0.03 150)` | `#0C1A0F` | Label on `accent` fill |
| `accent` | `oklch(0.7 0.15 160)` | `#23BA7D` | Accent fills, icons, large buttons |
| `accent_strong` | `oklch(0.78 0.14 160)` | `#56D298` | Accent for small text/icons; primary button fill (label = `accent_text_on_strong`) |
| `accent_text_on_strong` | `oklch(0.2 0.03 150)` | `#0C1A0F` | Label on `accent_strong` |
| `bubble_self` | `oklch(0.42 0.08 165)` | `#135B42` | Own message bubble |
| `bubble_self_text` | `oklch(0.97 0.01 150)` | `#F1F7F2` | Text in own bubble |
| `bubble_other` | `oklch(0.27 0.008 150)` | `#242824` | Other party bubble |
| `bubble_other_text` | `oklch(0.93 0.006 150)` | `#E5E9E6` | Text in other bubble |
| `unread_badge` | `oklch(0.7 0.15 160)` | `#23BA7D` | Unread count pill |
| `unread_badge_text` | `oklch(0.18 0.03 150)` | `#07150A` | Digits in unread pill |
| `danger` | `oklch(0.72 0.16 25)` | `#F97770` | Errors, destructive (text & fill) |
| `on_danger` | `oklch(0.18 0.02 25)` | `#1A0E0D` | Label on `danger` fill |
| `warning` | `oklch(0.8 0.15 80)` | `#F0B135` | Warning fill |
| `on_warning` | `oklch(0.22 0.03 70)` | `#24180A` | Label on `warning` fill |
| `warning_text` | `oklch(0.82 0.14 80)` | `#F3B94C` | Warning text on surface |
| `success` | `oklch(0.75 0.17 150)` | `#4BCB71` | Success text/icons |
| `focus_ring` | `oklch(0.72 0.14 255)` | `#65A7FA` | Keyboard focus ring (2px) |
| `selection` | `oklch(0.4 0.09 255)` | `#234877` | Text selection background |
| `link` | `oklch(0.75 0.12 255)` | `#79B1F9` | Hyperlinks |
| `qr_dark` | `oklch(0 0 0)` | `#000000` | Dark modules of the login QR code (same as light) |
| `qr_light` | `oklch(1 0 0)` | `#FFFFFF` | Light modules and quiet zone of the login QR code (same as light) |

### 5.3 Contrast check (computed 2026-12-08)

| Foreground on background | Target (WCAG 2.2) | Light: ratio / APCA Lc | Dark: ratio / APCA Lc |
|---|---|---|---|
| `text` on `bg` | ≥7:1 (AAA body) | 14.83 / +98 | 15.35 / −92 |
| `text` on `surface` | ≥7:1 (AAA body) | 15.76 / +102 | 14.31 / −92 |
| `text` on `surface_hover` | ≥7:1 (hovered row) | 13.63 / +92 | 11.71 / −89 |
| `text_muted` on `bg` | ≥4.5:1 (AA small text) | 5.55 / +75 | 8.81 / −60 |
| `text_muted` on `surface` | ≥4.5:1 (AA small text) | 5.90 / +79 | 8.21 / −59 |
| `border_strong` on `bg` | ≥3:1 (1.4.11 non-text) | 3.11 / +56 | 4.09 / −29 |
| `border_strong` on `surface` | ≥3:1 (1.4.11 non-text) | 3.30 / +60 | 3.81 / −28 |
| `text_on_accent` on `accent` | ≥4.5:1 (AA label) | 7.17 / +54 | 7.17 / +54 |
| `accent_text_on_strong` on `accent_strong` | ≥4.5:1 (AA label) | 5.19 / −80 | 9.46 / +67 |
| `accent_strong` on `surface` | ≥3:1 (1.4.11 icon) | 5.12 / +74 | 9.24 / −65 |
| `bubble_self_text` on `bubble_self` | ≥7:1 (AAA message) | 12.31 / +83 | 7.43 / −86 |
| `bubble_other_text` on `bubble_other` | ≥7:1 (AAA message) | 15.96 / +103 | 12.20 / −90 |
| `unread_badge_text` on `unread_badge` | ≥4.5:1 (AA badge) | 5.19 / −80 | 7.49 / +55 |
| `danger` on `surface` | ≥4.5:1 (AA error text) | 5.53 / +75 | 6.60 / −49 |
| `on_danger` on `danger` | ≥4.5:1 (AA label) | 5.60 / −82 | 7.10 / +52 |
| `on_warning` on `warning` | ≥4.5:1 (AA label) | 9.13 / +66 | 9.13 / +66 |
| `warning_text` on `surface` | ≥4.5:1 (AA text) | 5.55 / +77 | 9.90 / −69 |
| `success` on `surface` | ≥4.5:1 (AA text) | 4.70 / +72 | 8.42 / −61 |
| `focus_ring` on `bg` | ≥3:1 (1.4.11) | 4.40 / +67 | 7.58 / −53 |
| `focus_ring` on `surface` | ≥3:1 (1.4.11) | 4.68 / +71 | 7.07 / −52 |
| `text` on `selection` | ≥4.5:1 (AA selected text) | 10.84 / +78 | 7.56 / −81 |
| `link` on `surface` | ≥4.5:1 (AA link) | 6.03 / +79 | 7.91 / −57 |
| `link` on `bubble_other` | ≥4.5:1 (AA link in bubble) | 6.11 / +80 | 6.74 / −55 |
| `qr_dark` on `qr_light` | ≥7:1 (QR code) | 21.00 / +106 | 21.00 / +106 |

All listed pairs meet their WCAG 2.2 target (`theme::tokens` tests). Things to watch:

- **Light `bubble_other` (white) on `bg` is 1.08:1**, so the other party's bubble is barely distinguishable from the
  background. Give it a 1px `border` outline or a soft shadow in the light theme, as LINE itself does on plain
  backgrounds **[UNVERIFIED for current LINE desktop]**.
- **Dark `bubble_self_text` on `bubble_self` is 7.43:1**, close to the AAA edge. Don't raise `bubble_self` L
  without re-checking.
- **Light `success` is 4.70:1** and `border_strong` is 3.11:1, both near their limits.
- In APCA terms, dark-theme `text_muted` (|Lc| ≈ 60) and `danger` (|Lc| ≈ 49) are fine for UI labels but marginal for
  small body text. Keep error *messages* in `text` color with a `danger` icon if APCA is adopted later.

### 5.4 Editable file format (TOML)

File: **`$XDG_CONFIG_HOME/line4linux/theme.toml`** (`dirs::config_dir()` joined with `line_ipc::XDG_SUBDIR`), the
same `line4linux` subdirectory as every other XDG path ([linux-platform.md §9.2](linux-platform.md#92-layout-proposal-xdg-subdirectory-name-line4linux-runtime-directory-named-after-the-app-id)).
Settled 2026-12-08: the App ID names only the runtime directory and the desktop identities; an earlier draft of this
page put the file under the App ID instead. The theme gets its own file rather than a section of a general
`config.toml`, so it can be hot-reloaded and reset (by deleting it) on its own.

The defaults are compiled in (`app/line-gui/src/theme/tokens.rs`, the §5.1/§5.2 values). The file is optional and
lists only what it changes; every token name of §5.1/§5.2 is a key of `[light]` and `[dark]`. Example:

```toml
# theme.toml — line4linux palette (OKLCH). Values: "oklch(L C H)" | "oklch(L C H / A)" | "#RRGGBB[AA]".
# L: 0..1 or 0%..100%   C: ≥0 (≈0..0.37 in sRGB; 100% = 0.4)   H: degrees   A: 0..1 or %
# Out-of-gamut values are accepted and gamut-mapped (CSS Color 4) at load time.
version = 1

[light]
accent        = "oklch(0.62 0.14 250)"
accent_strong = "oklch(0.5 0.14 250)"

[dark]
bg            = "oklch(0.16 0.006 250)"
bubble_self   = "#1E4A7A"
```

Parsing rules (`theme/color.rs`, `theme/load.rs`):

- Accept a lowercase `oklch(` and whitespace-separated components with an optional `/ alpha`. H takes a number
  or a `deg` angle; commas and other functions are rejected.
- Accept `%` on L, C and A, per CSS ([§9.4](https://www.w3.org/TR/css-color-4/#specifying-oklab-oklch)). Clamp L and
  A to 0..1 and C to ≥ 0 at parse time, as CSS does. Hex is `#RRGGBB` or `#RRGGBBAA`, converted with §2.4.
- Reject `none`, since we don't interpolate.
- `version` must be `1` when present. A `mode` key (the palette choice of the first version of this file) is
  skipped with a warning: since 2026-12-09 the settings screen chooses the palette (`Settings::color_scheme`,
  owned by the daemon, so it survives GUI restarts), and the file holds only colours.
- Unknown keys produce a warning. A missing key falls back to the default; a missing file is the default theme.
- Errors and warnings are in Japanese, carry the line number (e.g. `theme.toml 12行目: "oklch(0.5 0.1)" の形式が不正です`),
  and are all reported at once, in file order, because the UI is Japanese-only.

### 5.5 Hot reload

1. A foreground task polls the file's modification time and size every 1 s with
   `cx.background_executor().timer(..)` (`theme/watch.rs`). Polling avoids adding `notify` and survives editors that
   save via rename.
2. The stat, the read and the parse run on the background executor. Every token is gamut-mapped and the §5.3
   contrast pairs are computed there.
3. If parsing fails, **keep the theme in use** and show an in-app toast with every error.
4. If it succeeds, update the `AppTheme` global, sync the `gpui_component::Theme` (§5.6), which refreshes every
   window. Contrast failures are warnings in a toast and do not block the reload: the owner may want unusual
   colors. Deleting the file goes back to the defaults.
5. The same checks run at start-up; the toast then appears in the first window.
6. A later settings screen can offer L/C/H sliders that write the same TOML. Show the gamut-mapped swatch and a ✗
   when a pair drops below its target.

### 5.6 Applying the palette in gpui-ce

```rust
// theme/mod.rs: resolved, gamut-mapped theme as a gpui Global (main thread only).
pub struct AppTheme { pub tokens: Tokens /* active palette, each field gpui::Rgba */, config: ThemeConfig, .. }

// In views (theme::ActiveTokens):
let t = cx.tokens();
div().bg(t.bubble_self).text_color(t.bubble_self_text).rounded_xl().px_3().py_2()

// Mirror into gpui_component's theme (fields are Hsla) after Theme::change(mode); gpui::rgb_to_hsla converts.
Theme::update(cx, |theme| {
    let c = &mut theme.colors;
    c.background = rgb_to_hsla(t.bg);              c.foreground = rgb_to_hsla(t.text);
    c.primary = rgb_to_hsla(t.accent_strong);      c.primary_foreground = rgb_to_hsla(t.accent_text_on_strong);
    c.primary_hover = c.primary.mix_oklab(c.foreground, 0.92);   // hover/active mixed in Oklab
    /* … every field listed in theme::mirror */
});
```

Field names were verified in [theme_color.rs](https://docs.rs/crate/gpui_ce_components/0.3.0/source/src/theme/theme_color.rs#61-347).
The `button_*` fields fall back to the base tokens (`button_primary` → `primary`, …) only when a theme
*config* is applied ([schema.rs L828-L834](https://docs.rs/crate/gpui_ce_components/0.3.0/source/src/theme/schema.rs#828-834)),
not when `colors` is edited directly as `mirror` does, while a primary button paints `tokens.button_primary`
([button.rs L982](https://docs.rs/crate/gpui_ce_components/0.3.0/source/src/button/button.rs#982)). Checked
2026-12-09: without setting them, primary buttons stayed the kit's default (white in the dark theme), so `mirror`
sets every `button_{primary,secondary,danger,warning,success}*` field from its base token. Check the hover/active
derivations visually.

The 「暗号化されていません」 badge (chat list and timeline header) uses `warning` / `on_warning`, not `danger`: it is a
persistent state, not an error (resolved 2026-12-08, §8 item 6).

With `ColorScheme::System` (the settings screen's 「システムに合わせる」, the default) the palette follows
`window.appearance()` and is updated via `window.observe_window_appearance(..)`; `Light` and `Dark` ignore it. gpui
reads the appearance from the portal's `org.freedesktop.appearance color-scheme`
([xdg_desktop_portal.rs L119-L190](https://docs.rs/crate/gpui_ce_linux/0.3.0/source/src/linux/xdg_desktop_portal.rs#119-190)).
On the owner's wlroots-style compositor (Hyprland, Sway or niri, with no GNOME/KDE), that setting is present only
if a portal backend implementing `Settings` is installed. `xdg-desktop-portal-gtk` reads the gsettings
`color-scheme` **[UNVERIFIED for the owner's setup; see [linux-platform.md](linux-platform.md)]**. Otherwise gpui
reports `NoPreference`, which it maps to `Light`. The settings screen therefore also offers explicit ライト and
ダーク, so the owner can pin the dark theme without a portal.

---

## 6. Japanese UI typography

| Aspect | Proposal | Source / reasoning |
|---|---|---|
| Primary family | **Noto Sans CJK JP** from the system (NixOS `noto-fonts-cjk-sans`), set as an explicit family. **Nothing is bundled**, and LINE Seed JP is not used (resolved 2026-12-03, integrator default) | gpui-ce's Linux default `.SystemUIFont` is IBM Plex Sans with **no CJK family** in its fallback list ([gpui-ce.md §4.2](gpui-ce.md#42-fonts-and-cjk-fallback)) |
| Fallback list (`Font::fallbacks`) | `["Noto Sans CJK JP", "Noto Sans JP", "Noto Color Emoji"]` | An explicit JP family avoids SC/TC Han glyphs **[INFERENCE]**. The emoji font must be CBDT, since COLRv1 is unsupported ([gpui-ce.md §4.2](gpui-ce.md#42-fonts-and-cjk-fallback)) |
| Base size | Root rem = 16 px (gpui default). Message body **15 px**; chat-list name 15 px semibold (600); preview / meta (timestamps, 既読, read counts) **12 px**; nothing below 11 px | gpui default `font_size: rems(1.)` ([style.rs L751-L755](https://docs.rs/crate/gpui-ce/0.3.0/source/src/style.rs#751-755)). Kanji become hard to read at very small pixel sizes **[INFERENCE]** |
| User scaling | One setting maps to `window.set_rem_size(px(14..=20))`, with all sizes in `rems` | [window.rs L3976-L3990](https://docs.rs/crate/gpui-ce/0.3.0/source/src/window.rs#3976-3990). After a change, call `ListState::remeasure()` ([gpui-ce.md §5.3](gpui-ce.md#53-long-chat-histories-list--liststate)) |
| Line height | Body **1.6** (`line_height(relative(1.6))`). Bubbles with short lines 1.5. Single-line labels 1.3–1.4. gpui's default φ ≈ 1.618 is already suitable | JLREQ: the Japanese line gap is usually between half-em and one em, i.e. line-height 1.5–2.0. Half-em is fine for short lines, and Western text uses about one-third em ([W3C JLREQ, Group Note 11 Aug 2020, §2.4.2 notes](https://www.w3.org/TR/jlreq/)) |
| Weights | 400 body, 600–700 names/headings. Avoid 300 on dark backgrounds | CJK strokes are dense, and thin weights lose contrast **[INFERENCE]** |
| Italic | **Never** for Japanese. Use weight or color for emphasis | CJK fonts have no italic, and synthetic oblique renders poorly (cf. Zed [#43895](https://github.com/zed-industries/zed/issues/43895)) |
| Letter spacing | 0 for body. Optional slight positive tracking (0.02–0.04 em) for 11–12 px meta text **[INFERENCE]** | `Styled::letter_spacing` exists in gpui-ce ([text.md L57](https://docs.rs/crate/gpui-ce/0.3.0/source/docs/guides/text.md#57)) |
| Line breaking | Default UAX #14 (kinsoku for 。、」「 is built in). See [gpui-ce.md §4.3](gpui-ce.md#43-line-breaking) | ICU4X line segmenter in Parley |
| Truncation | Chat list previews: `truncate()` (one line, ellipsis `…`). Names in headers: `truncate()` | [text.md L94-L120](https://docs.rs/crate/gpui-ce/0.3.0/source/docs/guides/text.md#94-120) |
| Date/time strings | Japanese constants and formats: `午前/午後 h:mm`, `昨日`, `M/d(曜)`, `yyyy/MM/dd`. Implement with `chrono` plus our own weekday table (`日月火水木金土`), with no i18n crate | Owner decision: Japanese-only UI, plain constants |

---

## 7. Implementation notes for line4linux-rs

- **Crate placement.** The whole theme system is GUI-local and lives in `app/line-gui/src/theme/`
  (`color.rs` math, parser and contrast; `tokens.rs` struct, defaults and contrast pairs; `load.rs` TOML and
  validation; `watch.rs` mtime polling; `mod.rs` the `AppTheme` global, mode and the `gpui_component` mirror). It
  does not belong in `line-core` or `line-ipc`. The theme file is GUI preference data, not daemon state. All UI
  strings, including theme error messages, are Japanese in `strings.rs`.
- **Dependencies.**
  - `toml` (workspace) parses the file. Its `toml::de::DeTable` keeps the spans of keys and values, which gives
    the line numbers of §5.4; no `serde` derive is needed.
  - `palette` is optional (§4). The in-house conversion targets `gpui::Rgba` directly.
  - `notify` is not needed: mtime polling (§5.5).
- **Unit tests** (deterministic, no GPU), all in `line-gui`:
  1. `#06C755` ↔ `oklch(0.7245 0.2053 148.63)` round trip (§2.5), kept as a conversion fixture.
  2. Gamut map of `oklch(0.70 0.30 150)` → `#00C248` (§3.1).
  3. Every hex value in §5.1/§5.2.
  4. Every contrast pair in §5.3 meets its target. This turns the table into a regression test, so palette edits
     in the defaults cannot silently break accessibility. The brand tokens stay ≥ 10° of hue away from LINE green.
  5. Parser accepts and rejects the forms listed in §5.4; the loader's errors, warnings and partial overrides.
  6. `#[gpui::test]`: mode and appearance switching, and a failed reload keeping the theme in use.
- **Where colors enter gpui.** Use only `Tokens` fields (`gpui::Rgba`). Views must not call `gpui::oklcha()` or
  `gpui_component::oklch()` with hand-typed values, since both skip gamut mapping. `app/line-gui/clippy.toml`
  enforces this with `disallowed-methods` (also `gpui::rgb`/`rgba`/`hsla` and the named-colour helpers).
- **Gradients and transitions.** gpui already interpolates gradients in Oklab, so hover transitions between two
  tokens look even without extra work.

## 8. Open questions / risks

1. ~~**Brand color use.**~~ **Resolved (owner, 2026-12-08):** avoid anything that suggests affiliation. Shift the
   accent away from `#06C755` (e.g. H 155, L 0.70 as a starting point). Only `accent*`, `bubble_self` and
   `unread_badge` change.
   Applied 2026-12-08: H 160 (bubbles H 165) with C ≤ 0.15, see §5.
2. **APCA versus WCAG 2.x.** We target WCAG 2.2 ratios. Should we also enforce APCA thresholds? If so, dark `danger`
   and `text_muted` need more lightness.
3. ~~**Bubble colors.**~~ **Resolved (owner, 2026-12-08):** differentiate from LINE rather than mimic it (same
   decision as 1).
4. **Wide gamut.** gpui renders in sRGB. There is no Display-P3 output, so OKLCH values beyond sRGB are always
   mapped down. That is acceptable but means the editor's "max chroma" depends on hue.
5. ~~**Font choice**~~ **Resolved 2026-12-03 (integrator default):** use the system's Noto Sans CJK JP as the
   explicit family, with no bundled LINE Seed JP. See [gpui-ce.md §4.2](gpui-ce.md#42-fonts-and-cjk-fallback).
6. ~~**Encryption badge color.**~~ **Resolved 2026-12-08 (integrator default):** 「暗号化されていません」 (shown when
   Letter Sealing is unavailable, per the 2026-12-03 owner decision) uses `warning` / `on_warning`, not `danger`,
   because it is a persistent state rather than an error. Design review may still move it to `warning_text`.

## Sources

| Source | Contributed |
|---|---|
| [Björn Ottosson, "A perceptual color space for image processing"](https://bottosson.github.io/posts/oklab/) (2020-12-23, matrices updated 2021-01-25) | Oklab definition, forward/inverse matrices |
| [Björn Ottosson, "sRGB gamut clipping"](https://bottosson.github.io/posts/gamutclipping/) (2021-01-25) | alternative analytic gamut clipping |
| [CSS Color Module Level 4, CRD 1 Dec 2026](https://www.w3.org/TR/css-color-4/): §9.4, §9.6, §10.2, §10.11, §14.1.1, §14.2, §14.2.2, §20.3 | `oklch()` syntax/ranges, conversions, sRGB transfer, gamut mapping algorithm, ΔEOK |
| [WCAG 2.2](https://www.w3.org/TR/WCAG22/) (SC 1.4.3, 1.4.6, 1.4.11; relative luminance) | contrast targets and formula |
| [Myndex/apca-w3 @ 6c5c066](https://github.com/Myndex/apca-w3/blob/6c5c066cf0c853507930a4239b129283b8e05353/src/apca-w3.js#L148-L172) | APCA 0.0.98G constants used for the Lc column |
| gpui-ce 0.3.0 crate source (`src/color.rs`, `styled.rs`, `lerp.rs`, `app.rs`, `window.rs`, `style.rs`, `docs/guides/text.md`) on docs.rs | native color support, setters, Oklab interpolation, rem/line-height defaults |
| gpui_ce_linux 0.3.0 `xdg_desktop_portal.rs` | system dark-mode detection |
| gpui_ce_components 0.3.0 (`theme/color.rs`, `theme_color.rs`, `theme/mod.rs`, `registry.rs`, `default-colors.json`) | oklch helper (clip), mix_oklab, parser limits, theme fields, hot reload |
| palette 0.7.7, color 0.3.3, csscolorparser 0.9.2 crate sources; crates.io API (oklab 1.1.2, okhsl 1.0.3) | crate comparison, clamping behaviour, versions, licenses |
| [LINE Design System: LINE Color Guide](https://designsystem.line.me/LDSM/foundation/color/line-color-guide-ex-en); [LINE Brand Logo Guideline v5 (Oct 2025)](https://vos.line-scdn.net/lbstw-static/images/uploads/download_files/feb27312b2deaea19feaa468ab151088/25_1001_LINE%E5%95%86%E6%A8%99guide_external_ver5.pdf) | LINE Green `#06C755`, gray scale, brand usage restrictions |
| [W3C JLREQ (Requirements for Japanese Text Layout)](https://www.w3.org/TR/jlreq/) | Japanese line-gap guidance |
| [LINE Seed](https://seed.line.me/) | OFL Japanese font (considered; not used per the 2026-12-03 default) |
| Zed issue [#43895](https://github.com/zed-industries/zed/issues/43895) | italic CJK rendering problems |
