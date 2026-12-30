// How an answer is drawn: Markdown as models write it, code with its colours, formulas. Made to be redrawn at every
// frame while the text arrives: a block of code not closed yet is already a block of code.

// ---------------------------------------------------------------- colours of the code
const CODE_WORDS = {
  js: "async await break case catch class const continue debugger default delete do else export extends false finally for from function get if import in instanceof interface let new null of return set static super switch this throw true try type typeof undefined var void while yield enum implements private public protected readonly as declare namespace abstract keyof never unknown any string number boolean",
  python: "and as assert async await break case class continue def del elif else except False finally for from global if import in is lambda match None nonlocal not or pass raise return self True try while with yield",
  rust: "as async await break const continue crate dyn else enum extern false fn for if impl in let loop match mod move mut pub ref return self Self static struct super trait true type unsafe use where while",
  go: "break case chan const continue default defer else fallthrough false for func go goto if import interface map nil package range return select struct switch true type var",
  c: "abstract as async await base bool boolean break byte case catch char class const constexpr continue data default delete do double else enum explicit extends extern false final finally float fn for foreach friend fun get goto if implements import in include inline instanceof int interface internal is let long namespace new null nullptr object operator out override package private protected public readonly record ref return sealed set short signed sizeof static string struct super suspend switch template this throw throws true try typedef typename union unsigned use using val var virtual void volatile when where while yield define ifdef ifndef endif elif func guard self nil echo function",
  sh: "alias break case cd continue do done echo elif else esac eval exec exit export false fi for function if in local read return select set shift source sudo test then trap true unset until while begin catch else elseif end filter finally foreach param process switch throw try",
  sql: "add all alter and as asc between by case check column commit constraint create cross database default delete desc distinct drop else end exists foreign from full group having if in index inner insert into is join key left like limit not null offset on or order outer primary references returning right rollback select set table then transaction union unique update using values view when where with",
};
const CODE_KIND = { // name on the block → [words, comment, strings]
  js: ["js", "//"], javascript: ["js", "//"], ts: ["js", "//"], typescript: ["js", "//"], jsx: ["js", "//"], tsx: ["js", "//"], mjs: ["js", "//"], cjs: ["js", "//"], node: ["js", "//"],
  py: ["python", "#"], python: ["python", "#"], python3: ["python", "#"], rs: ["rust", "//"], rust: ["rust", "//"], go: ["go", "//"], golang: ["go", "//"],
  c: ["c", "//"], h: ["c", "//"], cpp: ["c", "//"], "c++": ["c", "//"], hpp: ["c", "//"], cs: ["c", "//"], csharp: ["c", "//"], "c#": ["c", "//"], java: ["c", "//"], kotlin: ["c", "//"], kt: ["c", "//"], swift: ["c", "//"], dart: ["c", "//"], php: ["c", "//"], scala: ["c", "//"],
  sh: ["sh", "#"], bash: ["sh", "#"], shell: ["sh", "#"], zsh: ["sh", "#"], console: ["sh", "#"], powershell: ["sh", "#"], ps1: ["sh", "#"], dockerfile: ["sh", "#"], makefile: ["sh", "#"],
  ruby: ["python", "#"], rb: ["python", "#"], r: ["python", "#"], sql: ["sql", "--"], sqlite: ["sql", "--"], mysql: ["sql", "--"], postgresql: ["sql", "--"], lua: ["sh", "--"],
  yaml: ["", "#"], yml: ["", "#"], toml: ["", "#"], ini: ["", "#;"], conf: ["", "#"], env: ["", "#"], json: ["", ""], json5: ["", "//"], jsonc: ["", "//"], css: ["", ""], scss: ["", "//"],
  html: ["<"], xml: ["<"], svg: ["<"], vue: ["<"], svelte: ["<"], htm: ["<"],
};
const codeColours = new Map(); // the ones already done: the chat is redrawn many times
function colourCode(code, lang) {
  const kind = CODE_KIND[lang];
  if (!kind || code.length > 60000) return escapeHtml(code);
  const id = `${lang}\u0000${code}`;
  if (codeColours.has(id)) return codeColours.get(id);
  const span = (c, t) => `<span class="tk-${c}">${escapeHtml(t)}</span>`;
  let out = "", at = 0;
  const put = (m, html) => { out += escapeHtml(code.slice(at, m.index)) + html; at = m.index + m[0].length; };
  if (kind[0] === "<") {
    for (const m of code.matchAll(/<!--[\s\S]*?(?:-->|$)|<\/?[a-zA-Z][\w:-]*|\/?>|\b[\w:@.-]+(?==["'{])|"[^"\n]*"|'[^'\n]*'/g)) {
      const t = m[0];
      put(m, t.startsWith("<!--") ? span("c", t) : /^<|>$/.test(t) ? span("k", t) : /^["']/.test(t) ? span("s", t) : span("f", t));
    }
  } else {
    const [words, mark] = kind, set = new Set((CODE_WORDS[words] || "").split(" "));
    const line = mark === "//" ? "\\/\\/[^\\n]*|\\/\\*[\\s\\S]*?(?:\\*\\/|$)" : mark === "--" ? "--[^\\n]*|\\/\\*[\\s\\S]*?(?:\\*\\/|$)" : mark ? `(?:^|(?<!\\S))[${mark}][^\\n]*` : "\\/\\*[\\s\\S]*?(?:\\*\\/|$)";
    const re = commentSafe(line) || new RegExp(mark.startsWith("#") ? `[${mark}][^\\n]*` : line, "g");
    const all = new RegExp(`(${re.source})|("""[\\s\\S]*?(?:"""|$)|'''[\\s\\S]*?(?:'''|$)|"(?:\\\\.|[^"\\\\\\n])*"?|'(?:\\\\.|[^'\\\\\\n])*'?|\`(?:\\\\.|[^\`\\\\])*\`?)|(\\b\\d[\\d_]*(?:\\.\\d+)?(?:[eE][+-]?\\d+)?[a-zA-Z%]*\\b|#[0-9a-fA-F]{3,8}\\b)|([A-Za-z_$][\\w$-]*)`, "g");
    for (const m of code.matchAll(all)) {
      const t = m[0], next = code.slice(m.index + t.length).match(/^\s*(.)/)?.[1];
      if (m[1]) put(m, span("c", t));
      // a key of JSON is a name, not a text; in Rust 'a is a lifetime
      else if (m[2]) put(m, lang.startsWith("json") && next === ":" ? span("f", t) : words === "rust" && /^'\w+$/.test(t) ? escapeHtml(t) : span("s", t));
      else if (m[3]) put(m, span("n", t));
      else if (set.has(words === "sql" ? t.toLowerCase() : t)) put(m, span("k", t));
      else if (next === "(" && words) put(m, span("f", t));
      else if (!words && next && ":=".includes(next)) put(m, span("f", t));
    }
  }
  out += escapeHtml(code.slice(at));
  if (codeColours.size > 80) codeColours.delete(codeColours.keys().next().value);
  codeColours.set(id, out);
  return out;
}
// some engines still in use do not know "look behind": there a comment is anything after its mark
function commentSafe(source) { try { return new RegExp(source, "gm"); } catch (_) { return null; } }

// ---------------------------------------------------------------- formulas: from TeX to MathML, which the engine draws
const TEX_SIGNS = Object.fromEntries((
  "alpha α beta β gamma γ delta δ epsilon ϵ varepsilon ε zeta ζ eta η theta θ vartheta ϑ iota ι kappa κ lambda λ mu μ nu ν xi ξ omicron ο pi π varpi ϖ rho ρ varrho ϱ sigma σ varsigma ς tau τ upsilon υ phi ϕ varphi φ chi χ psi ψ omega ω " +
  "Gamma Γ Delta Δ Theta Θ Lambda Λ Xi Ξ Pi Π Sigma Σ Upsilon Υ Phi Φ Psi Ψ Omega Ω infty ∞ partial ∂ nabla ∇ hbar ℏ ell ℓ Re ℜ Im ℑ aleph ℵ emptyset ∅ varnothing ∅ angle ∠ degree ° triangle △ square □ checkmark ✓ prime ′ dots … ldots … cdots ⋯ vdots ⋮ ddots ⋱ imath ı jmath ȷ wp ℘").split(" ").reduce((a, x, i, l) => (i % 2 ? a : [...a, [x, l[i + 1]]]), []));
const TEX_OPS = Object.fromEntries((
  "cdot ⋅ times × div ÷ pm ± mp ∓ ast ∗ star ⋆ circ ∘ bullet ∙ oplus ⊕ ominus ⊖ otimes ⊗ odot ⊙ wedge ∧ land ∧ vee ∨ lor ∨ cap ∩ cup ∪ setminus ∖ neg ¬ lnot ¬ leq ≤ le ≤ geq ≥ ge ≥ neq ≠ ne ≠ ll ≪ gg ≫ approx ≈ equiv ≡ sim ∼ simeq ≃ cong ≅ propto ∝ leqslant ⩽ geqslant ⩾ prec ≺ succ ≻ in ∈ notin ∉ ni ∋ subset ⊂ supset ⊃ subseteq ⊆ supseteq ⊇ forall ∀ exists ∃ nexists ∄ perp ⊥ parallel ∥ mid ∣ nmid ∤ vdash ⊢ models ⊨ top ⊤ bot ⊥ therefore ∴ because ∵ " +
  "to → rightarrow → leftarrow ← gets ← leftrightarrow ↔ Rightarrow ⇒ Leftarrow ⇐ Leftrightarrow ⇔ implies ⟹ impliedby ⟸ iff ⟺ longrightarrow ⟶ longleftarrow ⟵ mapsto ↦ uparrow ↑ downarrow ↓ hookrightarrow ↪ rightharpoonup ⇀ rightleftharpoons ⇌ nearrow ↗ searrow ↘ colon : lbrace { rbrace } langle ⟨ rangle ⟩ lfloor ⌊ rfloor ⌋ lceil ⌈ rceil ⌉ lvert | rvert | vert | lVert ‖ rVert ‖ Vert ‖ backslash \\").split(" ").reduce((a, x, i, l) => (i % 2 ? a : [...a, [x, l[i + 1]]]), []));
const TEX_BIG = { sum: "∑", prod: "∏", coprod: "∐", bigcup: "⋃", bigcap: "⋂", bigoplus: "⨁", bigotimes: "⨂", bigvee: "⋁", bigwedge: "⋀", int: "∫", iint: "∬", iiint: "∭", oint: "∮" };
const TEX_NAMES = "arccos arcsin arctan arg cos cosh cot coth csc deg det dim exp gcd hom inf ker lg lim liminf limsup ln log max min mod Pr sec sin sinh sup tan tanh".split(" ");
const TEX_UNDER = new Set("det gcd inf lim liminf limsup max min Pr sup".split(" "));
const TEX_ACCENTS = { hat: "^", widehat: "^", bar: "‾", overline: "‾", vec: "→", overrightarrow: "→", dot: "˙", ddot: "¨", tilde: "~", widetilde: "~", check: "ˇ", breve: "˘", overbrace: "⏞" };
const TEX_SPACE = { ",": 0.17, ":": 0.22, ";": 0.28, "!": -0.17, " ": 0.25, quad: 1, qquad: 2, thinspace: 0.17, enspace: 0.5 };
const TEX_FENCE = { matrix: ["", ""], smallmatrix: ["", ""], pmatrix: ["(", ")"], bmatrix: ["[", "]"], Bmatrix: ["{", "}"], vmatrix: ["|", "|"], Vmatrix: ["‖", "‖"], cases: ["{", ""], array: ["", ""] };

/** Letters in another alphabet: ℝ, 𝐱, ℒ. */
function texLetters(t, style) {
  const odd = { bb: { C: "ℂ", H: "ℍ", N: "ℕ", P: "ℙ", Q: "ℚ", R: "ℝ", Z: "ℤ" }, cal: { B: "ℬ", E: "ℰ", F: "ℱ", H: "ℋ", I: "ℐ", L: "ℒ", M: "ℳ", R: "ℛ", e: "ℯ", g: "ℊ", o: "ℴ" }, frak: { C: "ℭ", H: "ℌ", I: "ℑ", R: "ℜ", Z: "ℨ" } }[style] || {};
  const [up, low, dig] = { bf: [0x1d400, 0x1d41a, 0x1d7ce], bb: [0x1d538, 0x1d552, 0x1d7d8], cal: [0x1d49c, 0x1d4b6], frak: [0x1d504, 0x1d51e], sf: [0x1d5a0, 0x1d5ba, 0x1d7e2], tt: [0x1d670, 0x1d68a, 0x1d7f6] }[style] || [];
  return [...t].map((c) => odd[c] || (up && c >= "A" && c <= "Z" ? String.fromCodePoint(up + c.charCodeAt(0) - 65) : low && c >= "a" && c <= "z" ? String.fromCodePoint(low + c.charCodeAt(0) - 97) : dig && c >= "0" && c <= "9" ? String.fromCodePoint(dig + +c) : c)).join("");
}

/** About how many lines tall a formula is: for the engines that do not stretch what is around it. */
function mathLines(html) {
  const rows = (html.match(/<mtr>/g) || []).length;
  return Math.max(1, rows * 1.3, /<mfrac/.test(html) ? (/<mfrac[^>]*>(?:(?!<\/mfrac>).)*<mfrac/.test(html) ? 3 : 2.1) : 1, /largeop[^>]*>[^<]*<\/mo>(?!<\/mrow>)/.test(html) && /<munder/.test(html) ? 2.3 : 1);
}

function texToMathml(tex, display) {
  const tk = tex.match(/\\[a-zA-Z]+\*?|\\[\s\S]|\d+(?:[.,]\d+)*|\s+|[\s\S]/g) || [];
  let i = 0, depth = 0;
  const esc = escapeHtml, row = (l) => (l.length === 1 ? l[0] : `<mrow>${l.join("")}</mrow>`);
  const skip = () => { while (i < tk.length && /^\s+$/.test(tk[i])) i++; };
  const peek = () => { skip(); return tk[i]; };
  /** The text of a {group}, as it is written. */
  const raw = () => {
    if (peek() !== "{") return tk[i++] || "";
    let n = 0, out = "";
    for (; i < tk.length; i++) { if (tk[i] === "{" && n++ === 0) continue; if (tk[i] === "}" && --n === 0) { i++; break; } out += tk[i]; }
    return out;
  };
  const arg = () => {
    if (peek() === "{") { i++; const l = list((t) => t === "}"); i++; return row(l); }
    return row(one() || ["<mrow></mrow>"]);
  };
  const fence = (t) => { const c = t?.startsWith("\\") ? (TEX_OPS[t.slice(1)] ?? { "\\{": "{", "\\}": "}", "\\|": "‖" }[t] ?? "") : t === "." ? "" : t || ""; return c; };
  const mo = (c, more = "") => `<mo${more}>${esc(c)}</mo>`;
  /** Brackets as tall as what they hold. */
  const tall = (c, inside) => (c ? `<mo class="fence" stretchy="true" style="--k:${mathLines(inside)}">${esc(c)}</mo>` : "");
  /** One thing with its ^ and _. */
  function one() {
    const t = peek();
    if (t === undefined) return null;
    if (++depth > 400) throw new Error("troppo annidata");
    let base = atom(), under = false;
    if (base === null) { depth--; return []; }
    if (typeof base === "object") ({ base, under } = base);
    let sub = "", sup = "", primes = "";
    for (;;) {
      const n = peek();
      if (n === "'") { primes += "′"; i++; } else if (n === "^" && !sup) { i++; sup = arg(); } else if (n === "_" && !sub) { i++; sub = arg(); } else if (n === "\\limits") { under = true; i++; } else if (n === "\\nolimits") { under = false; i++; } else break;
    }
    if (primes) sup = sup ? `<mrow>${mo(primes)}${sup}</mrow>` : mo(primes);
    depth--;
    if (!sub && !sup) return [base];
    if (under) return [sub && sup ? `<munderover>${base}${sub}${sup}</munderover>` : sub ? `<munder>${base}${sub}</munder>` : `<mover>${base}${sup}</mover>`];
    return [sub && sup ? `<msubsup>${base}${sub}${sup}</msubsup>` : sub ? `<msub>${base}${sub}</msub>` : `<msup>${base}${sup}</msup>`];
  }
  function atom() {
    const t = tk[i++];
    if (t === "{") { const l = list((x) => x === "}"); i++; return row(l.length ? l : ["<mrow></mrow>"]); }
    if (/^\d/.test(t)) return `<mn>${t}</mn>`;
    if (/^[a-zA-Z]$/.test(t)) return `<mi>${t}</mi>`;
    if (t === "^" || t === "_") { i--; return "<mrow></mrow>"; }
    if (t === "~") return '<mspace width="0.25em"/>';
    if (t === "&" || t === "%") return null;
    if (!t.startsWith("\\")) return /[\p{L}]/u.test(t) ? `<mi>${esc(t)}</mi>` : mo(t === "-" ? "−" : t === "*" ? "∗" : t, "()[]|".includes(t) ? ' stretchy="false"' : "");
    const c = t.slice(1);
    if (TEX_SPACE[c] !== undefined) return `<mspace width="${TEX_SPACE[c]}em"/>`;
    if (TEX_SIGNS[c]) return `<mi>${TEX_SIGNS[c]}</mi>`;
    if (TEX_BIG[c]) return { base: mo(TEX_BIG[c], ' largeop="true"'), under: display && !c.includes("int") };
    if (TEX_NAMES.includes(c)) return { base: `<mi mathvariant="normal">${c.replace(/^lim(inf|sup)$/, "lim $1")}</mi><mspace width="0.1em"/>`.replace(/^(.*)$/, "<mrow>$1</mrow>"), under: display && TEX_UNDER.has(c) };
    if (TEX_OPS[c]) return mo(TEX_OPS[c], "(){}[]|‖⟨⟩⌊⌋⌈⌉".includes(TEX_OPS[c]) ? ' stretchy="false"' : "");
    if (TEX_ACCENTS[c]) { const a = arg(); return { base: `<mover accent="true">${a}${mo(TEX_ACCENTS[c], c.length > 5 ? ' stretchy="true"' : ' stretchy="false"')}</mover>`, under: c === "overbrace" }; }
    switch (c) {
      case "frac": case "dfrac": case "tfrac": case "cfrac": { const a = arg(), b = arg(); return `<mfrac>${a}${b}</mfrac>`; }
      case "binom": case "dbinom": case "tbinom": { const a = arg(), b = arg(); return `<mrow>${mo("(")}<mfrac linethickness="0">${a}${b}</mfrac>${mo(")")}</mrow>`; }
      case "sqrt": {
        if (peek() === "[") { i++; const n = row(list((x) => x === "]")); i++; return `<mroot>${arg()}${n}</mroot>`; }
        return `<msqrt>${arg()}</msqrt>`;
      }
      case "left": {
        const a = fence((skip(), tk[i++])), l = [];
        while (i < tk.length && peek() !== "\\right") { if (peek() === "\\middle") { i++; l.push(mo(fence((skip(), tk[i++])), ' stretchy="true"')); } else l.push(...list((x) => x === "\\right" || x === "\\middle")); }
        i++;
        const b = fence((skip(), tk[i++]));
        return `<mrow>${tall(a, l.join(""))}${l.join("")}${tall(b, l.join(""))}</mrow>`;
      }
      case "text": case "textrm": case "mbox": case "textnormal": case "textit": case "tag": return `<mtext>${esc(raw()).replace(/^ | $/g, "\u00a0")}</mtext>`;
      case "textbf": return `<mtext><b>${esc(raw())}</b></mtext>`;
      case "mathrm": case "operatorname": case "operatorname*": case "rm": { const x = raw(); return { base: /\\/.test(x) ? texInner(x) : `<mi mathvariant="normal">${esc(x)}</mi>`, under: c === "operatorname*" && display }; }
      case "mathbf": case "boldsymbol": case "bm": case "mathbb": case "mathcal": case "mathscr": case "mathfrak": case "mathsf": case "mathtt": case "mathit": {
        const x = raw(), k = { mathbf: "bf", boldsymbol: "bf", bm: "bf", mathbb: "bb", mathcal: "cal", mathscr: "cal", mathfrak: "frak", mathsf: "sf", mathtt: "tt" }[c];
        return /^[\w\s]*$/.test(x) ? `<mi${[...x].length === 1 ? ' mathvariant="normal"' : ""}>${esc(texLetters(x, k))}</mi>` : texInner(x);
      }
      case "underline": return `<munder>${arg()}${mo("_", ' stretchy="true"')}</munder>`;
      case "underbrace": return { base: `<munder>${arg()}${mo("⏟", ' stretchy="true"')}</munder>`, under: true };
      case "overset": case "stackrel": { const a = arg(), b = arg(); return `<mover>${b}${a}</mover>`; }
      case "underset": { const a = arg(), b = arg(); return `<munder>${b}${a}</munder>`; }
      case "pmod": return `<mrow>${mo("(")}<mi mathvariant="normal">mod</mi><mspace width="0.3em"/>${arg()}${mo(")")}</mrow>`;
      case "bmod": return '<mrow><mspace width="0.2em"/><mi mathvariant="normal">mod</mi><mspace width="0.2em"/></mrow>';
      case "not": { const x = row(one() || []); return x.replace(/<\/m[oi]>$/, "\u0338$&"); }
      case "boxed": case "fbox": return `<mrow class="math-box">${arg()}</mrow>`;
      case "phantom": return `<mphantom>${arg()}</mphantom>`;
      case "color": case "textcolor": raw(); return c === "textcolor" ? arg() : null;
      case "label": raw(); return null;
      case "begin": {
        const name = raw().replace("*", "");
        if (name === "array" && peek() === "{") raw();
        const rows = [[]];
        while (i < tk.length && peek() !== "\\end") {
          rows.at(-1).push(row(list((x) => x === "&" || x === "\\\\" || x === "\\end")));
          if (peek() === "&") i++;
          else if (peek() === "\\\\") { i++; if (peek() === "[") { while (i < tk.length && tk[i++] !== "]"); } rows.push([]); }
        }
        i++; raw();
        if (rows.length > 1 && !rows.at(-1).join("").replace(/<\/?mrow>/g, "")) rows.pop();
        const [a, b] = TEX_FENCE[name] || ["", ""];
        const table = `<mtable${name === "cases" || !TEX_FENCE[name] ? ' class="math-left"' : ""}>${rows.map((r) => `<mtr>${r.map((x) => `<mtd>${x}</mtd>`).join("")}</mtr>`).join("")}</mtable>`;
        return a || b ? `<mrow>${tall(a, table)}${table}${tall(b, table)}</mrow>` : table;
      }
      case "{": case "}": return mo(c, ' stretchy="false"');
      case "|": return mo("‖", ' stretchy="false"');
      case "%": case "$": case "#": case "&": case "_": return `<mtext>${esc(c)}</mtext>`;
      case "\\": return '<mspace linebreak="newline"/>';
      default:
        if (/^(displaystyle|textstyle|scriptstyle|big[lrg]*|Big[lrg]*|limits|nonumber|notag|hline|centering|end|right|middle|strut|mathstrut)$/.test(c)) return null;
        return `<mtext>${esc(t)}</mtext>`;
    }
  }
  function list(stop) {
    const l = [];
    while (i < tk.length) {
      const t = peek();
      if (t === undefined || stop(t)) break;
      if (t === "}") { i++; continue; } // one too many
      l.push(...(one() || []));
    }
    return l;
  }
  const texInner = (x) => texToMathml(x, display).replace(/^<math[^>]*>|<\/math>$/g, "");
  let all = list(() => false);
  // lines outside of a table
  if (tk.includes("\\\\") && all.some((x) => x.includes("linebreak"))) {
    const rows = [[]];
    for (const x of all) if (x.includes("linebreak")) rows.push([]); else rows.at(-1).push(x);
    all = [`<mtable class="math-left">${rows.map((r) => `<mtr><mtd>${row(r)}</mtd></mtr>`).join("")}</mtable>`];
  }
  return `<math${display ? ' display="block"' : ""}>${row(all)}</math>`;
}

/** Without a font made for formulas (Android) the brackets keep their size: the style stretches them (theme.css). */
let mathSeen = false;
function lookAtMath() {
  if (mathSeen || !document.body) return;
  mathSeen = true;
  const t = document.createElement("div");
  t.style.cssText = "position:absolute;visibility:hidden;font-size:16px";
  t.innerHTML = '<math><mrow><mo stretchy="true">(</mo><mspace width="1px" height="60px"/></mrow></math>';
  document.body.appendChild(t);
  document.documentElement.classList.toggle("math-flat", t.querySelector("mo").getBoundingClientRect().height < 45);
  t.remove();
}

const mathDone = new Map();
/** A formula as HTML; one that cannot be read stays as it was written. */
function mathHtml(tex, display) {
  const t = tex.trim(), id = `${display ? 1 : 0}${t}`;
  if (mathDone.has(id)) return mathDone.get(id);
  if (typeof document !== "undefined") lookAtMath();
  let html;
  try { html = t.length > 6000 ? "" : texToMathml(t, display); } catch (_) { html = ""; }
  html = html || `<code class="inline-code">${escapeHtml(t)}</code>`;
  html = display ? `<div class="math-block" title="${escapeHtml(t)}">${html}</div>` : `<span class="math-inline" title="${escapeHtml(t)}">${html}</span>`;
  if (mathDone.size > 400) mathDone.delete(mathDone.keys().next().value);
  mathDone.set(id, html);
  return html;
}

// ---------------------------------------------------------------- inside a line
const SAFE_TAGS = "sub|sup|kbd|mark|u|b|i|s|strong|em|small|del|ins";
const SAFE_TAG = new RegExp(`&lt;(/?)(${SAFE_TAGS})&gt;`, "gi");
const linesDone = new Map(); // while an answer arrives the lines before the last one do not change
function formatInlineMarkdown(text) {
  if (!/[`*_~=$\\[<&>"\u0002\u0003]|https?:/.test(text)) return text; // nothing to do, most of the times
  let html = linesDone.get(text);
  if (html === undefined) {
    html = inlineHtml(text);
    if (linesDone.size > 1500) for (const k of [...linesDone.keys()].slice(0, 500)) linesDone.delete(k);
    linesDone.set(text, html);
  }
  return html;
}
function inlineHtml(text) {
  const kept = [];
  const keep = (html) => `\u0002${kept.push(html) - 1}\u0003`;
  const link = (label, url) => keep(`<a href="#" data-ext-url="${escapeHtml(url)}">`) + label + keep("</a>");
  let s = String(text).replace(/[\u0002\u0003]/g, "");
  s = s.replace(/(`+)([^`]|[^`][\s\S]*?[^`])\1(?!`)/g, (_, q, c) => keep(`<code class="inline-code">${escapeHtml(c.replace(/^ (.*\S.*) $/s, "$1"))}</code>`));
  s = s.replace(/\\\(([\s\S]+?)\\\)/g, (_, t) => keep(mathHtml(t)));
  s = s.replace(/\$\$([\s\S]+?)\$\$|\\\[([\s\S]+?)\\\]/g, (_, a, b) => keep(mathHtml(a || b, true)));
  // $…$ is a formula only when it cannot be money: "$5 and $10", "da $5 a $10"
  s = s.replace(/(^|[^\\$\w])\$([^\s$](?:[^$\n]*[^\s$\\])?)\$(?![\w$])/g, (all, before, t) => (/^[\d.,]+$|^[a-zA-Z]{3,}$|^\d[\d.,]*\s+[a-zàèéìòù]{2,}/i.test(t) && !/[\\^_=]/.test(t) ? all : before + keep(mathHtml(t))));
  s = s.replace(/\\([\\`*_{}[\]()#+\-.!|~$<>&"'=:,;%?/@^])/g, (_, c) => keep(escapeHtml(c)));
  // a picture of a page is a link: loading it by itself would tell its owner what is in the chat
  s = s.replace(/!?\[((?:[^[\]]|\[[^[\]]*\])*)\]\(\s*<?((?:https?:\/\/|mailto:)(?:[^\s()<>]|\([^\s()]*\))+)>?(?:\s+["'(][^)]*["')])?\s*\)/g, (_, label, url) => link(label.trim() || url, url));
  s = s.replace(/<(https?:\/\/[^\s<>]+|mailto:[^\s<>]+)>/g, (_, url) => link(url.replace(/^mailto:/, ""), url));
  s = s.replace(/(^|[\s(\[«"'*_:])(https?:\/\/[^\s<>\u0002\u0003]*[^\s<>\u0002\u0003.,;:!?)\]}'"*_»])/g, (_, before, url) => before + link(url.replace(/^https?:\/\/(www\.)?/, "").replace(/\/$/, ""), url));
  s = escapeHtml(s);
  s = s.replace(/&lt;br\s*\/?&gt;/gi, "<br>").replace(SAFE_TAG, (_, end, tag) => `<${end}${tag.toLowerCase()}>`);
  s = s.replace(/\*\*\*(?=\S)([\s\S]*?\S)\*\*\*/g, "<strong><em>$1</em></strong>");
  s = s.replace(/\*\*(?=\S)([\s\S]*?\S)\*\*(?!\*)/g, "<strong>$1</strong>").replace(/(^|[^\w\\])__(?=\S)([\s\S]*?\S)__(?!\w)/g, "$1<strong>$2</strong>");
  s = s.replace(/(^|[^*\w\\])\*(?=[^\s*])([^*]*?[^\s*])\*(?![*\w])/g, "$1<em>$2</em>").replace(/(^|[^\w\\])_(?=[^\s_])([^_]*?[^\s_])_(?!\w)/g, "$1<em>$2</em>");
  s = s.replace(/~~(?=\S)([\s\S]*?\S)~~/g, "<del>$1</del>").replace(/==(?=\S)([^=]*?\S)==/g, "<mark>$1</mark>");
  for (let k = 0; k < 4 && s.includes("\u0002"); k++) s = s.replace(/\u0002(\d+)\u0003/g, (_, n) => kept[n] ?? "");
  return s;
}

// ---------------------------------------------------------------- long texts
// A long text that grows (a code being written, thoughts) is drawn in pieces: the ones before the last do not change, and only
// what changes is laid out again. In one piece, every letter of a code of a thousand lines cost a phone a tenth of a second.
const PIECE = 40;
/** `rows`: its lines do not turn at the edge, so how tall a piece is is known also when it is not laid out (theme.css). */
function growingText(box, text, rows) {
  const lines = String(text || "").split("\n");
  for (let i = 0; i < lines.length; i += PIECE) {
    const d = document.createElement("div"), whole = rows && i + PIECE < lines.length;
    d.className = whole ? "piece asleep" : "piece";
    if (whole) d.style.setProperty("--n", PIECE);
    d.textContent = lines.slice(i, i + PIECE).join("\n");
    box.append(d);
  }
}
/** A code with its colours, in pieces too: the ones out of sight are not laid out at all. A colour that goes over the end of a
 *  piece starts again in the next one. */
function colouredPieces(html) {
  const lines = html.split("\n");
  if (lines.length < 3 * PIECE) return html;
  let out = "", open = "";
  for (let i = 0; i < lines.length; i += PIECE) {
    const part = lines.slice(i, i + PIECE), t = part.join("\n"), before = open, a = t.lastIndexOf("<span"), b = t.lastIndexOf("</span>");
    if (a >= 0 || b >= 0) open = a > b ? t.slice(a, t.indexOf(">", a) + 1) : "";
    out += `<div class="piece asleep" style="--n:${part.length}">${before}${t}${open ? "</span>" : ""}</div>`;
  }
  return out;
}

// ---------------------------------------------------------------- a block of code
/** `open`: still being written. */
function codeBlock(code, lang, open) {
  if (lang === "visual" && !open && typeof renderVisualBlock === "function") return renderVisualBlock(code);
  const wrap = document.createElement("div");
  wrap.className = "code-block";
  const low = lang.toLowerCase();
  wrap.innerHTML = `<div class="code-head"><span>${escapeHtml(lang === "visual" ? "Spiegazione interattiva" : lang || "codice")}</span><div class="code-head-actions"></div></div><pre></pre>`;
  const pre = wrap.lastChild, actions = wrap.querySelector(".code-head-actions");
  // while it arrives without colours: thousands of coloured words compared at every frame would slow the phone down
  if (low === "diff" || low === "patch") { pre.className = "diff-pre"; pre.innerHTML = renderDiffLinesHtml(code); } else if (open) growingText(pre, code, true); else pre.innerHTML = colouredPieces(colourCode(code, low));
  const button = (label, run) => { const b = document.createElement("button"); b.className = "btn-mini"; b.textContent = label; b.addEventListener("click", () => run(b)); actions.appendChild(b); };
  if (!open && (low === "html" || low === "svg" || low === "xml" && code.trim().startsWith("<svg"))) {
    let frame = null;
    button("▶ Anteprima", (b) => {
      if (!frame) {
        frame = document.createElement("iframe");
        frame.className = "code-preview-frame";
        fillFrame(frame, /<!doctype|<html/i.test(code)
          ? /<\/body>/i.test(code) ? code.replace(/<\/body>/i, () => PAGE_SIZE + "</body>") : code + PAGE_SIZE
          : `<!doctype html><html><head><meta charset="utf-8"><style>html,body{margin:0;padding:10px;background:#fff;color:#111;font:14px/1.5 system-ui,sans-serif}svg{max-width:100%;height:auto}</style></head><body>${code}${PAGE_SIZE}</body></html>`);
        wrap.appendChild(frame);
        frame.hidden = true;
      }
      const show = frame.hidden;
      frame.hidden = !show;
      pre.hidden = show;
      b.textContent = show ? "Codice" : "▶ Anteprima";
    });
    if (typeof tryApp === "function") {
      const b = document.createElement("button");
      b.className = "btn-mini";
      b.textContent = "▶ Browser";
      b.title = "Apri e prova nel browser integrato (con console errori, Punta elemento e vista telefono/PC)";
      b.addEventListener("click", () => tryApp({ html: code }));
      actions.appendChild(b);
    }
  } else if (!open && (low === "jsx" || low === "tsx" || low === "react") && typeof tryApp === "function") {
    const b = document.createElement("button");
    b.className = "btn-mini";
    b.textContent = "▶ Browser";
    b.title = "Esegui e prova questo componente React nel browser integrato";
    b.addEventListener("click", () => tryApp({ html: code, kind: "jsx" }));
    actions.appendChild(b);
  }
  button("Copia", (b) => { navigator.clipboard?.writeText(code); b.textContent = "Copiato"; setTimeout(() => { b.textContent = "Copia"; }, 1400); });
  return wrap;
}

// ---------------------------------------------------------------- blocks
const MD_FENCE = /^(\s*)(`{3,}|~{3,})\s*([^`]*)$/, MD_ITEM = /^(\s*)([-*+•]|\d{1,9}[.)])(?:(\s+)(.*)|$)/, MD_RULE = /^\s*(?:(?:-\s*){3,}|(?:\*\s*){3,}|(?:_\s*){3,})$/;
const MD_COLS = /^\s*\|?\s*:?-+:?\s*(?:\|\s*:?-+:?\s*)*\|?\s*$/;
const indentOf = (l) => l.match(/^\s*/)[0].replace(/\t/g, "    ").length;
const outdent = (l, n) => { let k = 0, w = 0; while (k < l.length && w < n && /\s/.test(l[k])) { w += l[k] === "\t" ? 4 : 1; k++; } return l.slice(k); };

function tableCells(row) {
  const cells = row.trim().replace(/^\|/, "").replace(/([^\\]|^)\|$/, "$1");
  // a | inside code or written \| is not a border
  const out = [""]; let code = false;
  for (let i = 0; i < cells.length; i++) {
    if (cells[i] === "\\" && cells[i + 1] === "|") { out[out.length - 1] += "|"; i++; } else if (cells[i] === "`") { code = !code; out[out.length - 1] += "`"; } else if (cells[i] === "|" && !(code && cells.indexOf("`", i) > 0)) out.push(""); else out[out.length - 1] += cells[i];
  }
  return out.map((c) => c.trim());
}

/** `starts`: filled with the line where each block of `parent` begins. */
function mdBlocks(parent, lines, level = 0, starts = null) {
  const add = (tag, html, cls) => { const e = document.createElement(tag); if (html != null) e.innerHTML = html; if (cls) e.className = cls; parent.appendChild(e); return e; };
  let para = [], paraAt = 0, begun = 0;
  const mark = (line) => { if (starts) while (starts.length < parent.childNodes.length) starts.push(line); };
  const flush = () => { if (para.length) add("p", para.map((l) => l.trim()).map((l, i) => formatInlineMarkdown(l.replace(/\\$/, "")) + (i < para.length - 1 ? "<br>" : "")).join("")); para = []; mark(paraAt); };
  for (let i = 0; i < lines.length; i++) {
    mark(begun); // the block before
    begun = i;
    const line = lines[i], t = line.trim();
    if (!t) { flush(); continue; }
    const fence = line.match(MD_FENCE);
    if (fence) {
      flush();
      const n = indentOf(line), close = new RegExp(`^\\s*${fence[2][0]}{${fence[2].length},}\\s*$`), code = [];
      let k = i + 1;
      for (; k < lines.length && !close.test(lines[k]); k++) code.push(outdent(lines[k], n));
      parent.appendChild(codeBlock(code.join("\n"), fence[3].trim().split(/[\s{]/)[0], k >= lines.length));
      i = k;
      continue;
    }
    if (t.startsWith("$$") || t.startsWith("\\[")) {
      const end = t.startsWith("$$") ? "$$" : "\\]", body = [];
      let k = i, rest = line.trim().slice(2), at = rest.indexOf(end);
      while (at < 0 && k + 1 < lines.length && !lines[k + 1].match(MD_FENCE)) { body.push(rest); rest = lines[++k]; at = rest.indexOf(end); }
      if (at >= 0) {
        flush();
        const after = rest.slice(at + 2).trim();
        parent.insertAdjacentHTML("beforeend", mathHtml([...body, rest.slice(0, at)].join("\n"), true));
        if (after && !/^[.,;]$/.test(after)) { mark(begun); paraAt = begun; para.push(after); }
        i = k;
        continue;
      }
      // still arriving
      if (k + 1 >= lines.length) { flush(); add("div", escapeHtml(lines.slice(i).join("\n")), "math-wait"); return; }
    }
    const head = t.match(/^(#{1,6})\s+(.*?)(?:\s+#+)?$/);
    if (head) { flush(); add(`h${head[1].length}`, formatInlineMarkdown(head[2])); continue; }
    if (MD_RULE.test(line)) { flush(); add("hr"); continue; }
    if (t.startsWith(">")) {
      flush();
      const inside = [];
      for (; i < lines.length && (lines[i].trim().startsWith(">") || lines[i].trim() && inside.length && !MD_ITEM.test(lines[i]) && !MD_FENCE.test(lines[i]) && !/^\s*#/.test(lines[i])); i++) inside.push(lines[i].replace(/^\s*>\s?/, ""));
      i--;
      const q = add("blockquote"), note = inside[0]?.trim().match(/^\[!(NOTE|TIP|IMPORTANT|WARNING|CAUTION)\]$/i);
      if (note) { q.className = `md-note ${note[1].toLowerCase()}`; inside.shift(); }
      if (level < 8) mdBlocks(q, inside, level + 1); else q.textContent = inside.join("\n");
      continue;
    }
    if (t.startsWith("|") && (t.endsWith("|") && t.length > 1 || MD_COLS.test(lines[i + 1] || "")) || t.includes("|") && MD_COLS.test(lines[i + 1] || "") && lines[i + 1].includes("|")) {
      flush();
      const rows = [];
      for (; i < lines.length && lines[i].includes("|") && lines[i].trim(); i++) rows.push(lines[i]);
      i--;
      const cols = rows[1] && MD_COLS.test(rows[1]) ? tableCells(rows[1]).map((c) => (/^:-*:$/.test(c) ? "center" : /-:$/.test(c) ? "right" : "")) : null;
      const cell = (tag) => (c, k) => `<${tag}${cols?.[k] ? ` style="text-align:${cols[k]}"` : ""}>${formatInlineMarkdown(c)}</${tag}>`;
      const width = tableCells(rows[0]).length;
      add("div", `<table><thead><tr>${tableCells(rows[0]).map(cell("th")).join("")}</tr></thead><tbody>${rows.slice(cols ? 2 : 1).map((r) => { const c = tableCells(r); while (c.length < width) c.push(""); return `<tr>${c.map(cell("td")).join("")}</tr>`; }).join("")}</tbody></table>`, "table-wrap");
      continue;
    }
    const item = line.match(MD_ITEM);
    // "2024. …" in the middle of a sentence is not a list
    if (item && !(para.length && /^\d/.test(item[2]) && !/^1[.)]/.test(item[2]))) {
      flush();
      const base = indentOf(line), ordered = /^\d/.test(item[2]);
      const list = add(ordered ? "ol" : "ul");
      if (ordered && parseInt(item[2], 10) !== 1) list.start = parseInt(item[2], 10);
      while (i < lines.length) {
        const m = lines[i].match(MD_ITEM);
        if (!m || indentOf(lines[i]) > base + 1 || /^\d/.test(m[2]) !== ordered || MD_RULE.test(lines[i])) break;
        const own = [m[4] || ""];
        const inner = m[1].replace(/\t/g, "    ").length + m[2].length + Math.min(m[3]?.length || 1, 4);
        let k = i + 1;
        for (; k < lines.length; k++) {
          const l = lines[k];
          if (!l.trim()) {
            // an empty line: the item goes on if what follows is under it
            let n = k + 1;
            while (n < lines.length && !lines[n].trim()) n++;
            if (n >= lines.length || indentOf(lines[n]) <= base) break;
            own.push("");
            continue;
          }
          if (indentOf(l) > base) {
            if (indentOf(l) <= base + 1 && MD_ITEM.test(l)) break;
            // the whole of a block of code, also the lines that are less indented
            own.push(outdent(l, inner));
            const f = l.match(MD_FENCE);
            if (f) {
              const close = new RegExp(`^\\s*${f[2][0]}{${f[2].length},}\\s*$`);
              for (k++; k < lines.length; k++) { own.push(outdent(lines[k], inner)); if (close.test(lines[k])) break; }
            }
          } else if (lines[k - 1].trim() && !MD_ITEM.test(l) && !MD_FENCE.test(l) && !/^\s*(#{1,6}\s|>|\||\$\$|\\\[)/.test(l) && !MD_RULE.test(l)) own.push(l); // the sentence goes on
          else break;
        }
        const li = document.createElement("li");
        list.appendChild(li);
        const task = own[0].match(/^\[([ xX])\]\s+(.*)$/);
        if (task) { li.className = `task${task[1] === " " ? "" : " done"}`; own[0] = task[2]; }
        if (level < 12) mdBlocks(li, own, level + 1); else li.textContent = own.join("\n");
        // the first line is the text of the item, not a paragraph in it
        if (li.firstElementChild?.tagName === "P") li.firstElementChild.replaceWith(...li.firstElementChild.childNodes);
        // empty lines before the next item do not end the list
        let n = k;
        while (n < lines.length && !lines[n].trim()) n++;
        const next = lines[n]?.match(MD_ITEM);
        i = k;
        if (n > k && next && Math.abs(indentOf(lines[n]) - base) <= 1 && /^\d/.test(next[2]) === ordered) i = n;
        else if (n > k) break;
      }
      i--;
      continue;
    }
    if (!para.length) paraAt = i;
    para.push(line);
  }
  mark(begun);
  flush();
}

/** `live`: { memo, old } while the text arrives and what is drawn will be compared with `old` (morphChildren). Only the
 *  last blocks can still change: the ones before are not made again, a <md-same> says how many they are. */
function renderMarkdownInto(container, rawText, live = null) {
  container.innerHTML = "";
  const box = document.createElement("div");
  const text = String(rawText || "").replace(/\r\n?/g, "\n");
  const was = live?.memo.drawn, same = was && was.n && live.old?.childNodes.length > was.n && text.startsWith(was.text) ? was : null;
  const lines = text.slice(same ? same.text.length : 0).split("\n"), starts = [];
  mdBlocks(box, lines, 0, starts);
  if (!box.childNodes.length) return;
  box.querySelectorAll("a[data-ext-url]").forEach((a) => a.addEventListener("click", (e) => { e.preventDefault(); openExternal(a.dataset.extUrl); }));
  if (live) {
    // all but the last two: the one before the last still has the dot that follows the writing (never in a code or a table)
    let k = starts.length - 2;
    if (k >= 0 && box.childNodes[k].matches?.(".code-block, .table-wrap")) k++;
    while (k > 0 && starts[k] === starts[k - 1]) k--;
    const done = Math.max(0, k), before = same || { text: "", n: 0 };
    live.memo.drawn = { text: done ? before.text + lines.slice(0, starts[done]).join("\n") + "\n" : before.text, n: before.n + done };
    if (same) { const m = document.createElement("md-same"); m.dataset.n = same.n; box.prepend(m); }
  }
  container.appendChild(box);
}
