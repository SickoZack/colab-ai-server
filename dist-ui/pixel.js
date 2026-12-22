// Small pixel icons of the chat tiles, and the app logo repeated inside the pages (always the original drawing).
(() => {
  const DRAW = {
    news: ["########..", "#......#..", "#.####.###", "#......#.#", "#.####.#.#", "#......#.#", "#.####.#.#", "#......#.#", "##########"],
    search: ["..####....", ".#....#...", "#......#..", "#......#..", "#......#..", ".#....#...", "..####....", "......##..", ".......##.", "........##"],
    code: ["###########", "#.........#", "#.#.......#", "#..#......#", "#...#.....#", "#..#......#", "#.#..####.#", "#.........#", "###########"],
    bulb: ["..#####..", ".#.....#.", "#.......#", "#.......#", "#.......#", ".#.....#.", "..#...#..", "..#####..", ".........", "..#####..", "...###..."],
  };
  // horizontal runs of filled cells become one rectangle each
  const path = (rows) => {
    let d = "";
    rows.forEach((r, y) => {
      for (const m of r.matchAll(/#+/g)) d += `M${m.index} ${y}h${m[0].length}v1h-${m[0].length}z`;
    });
    return d;
  };
  function fill(root = document) {
    const logo = document.querySelector(".brand-dot svg");
    root.querySelectorAll("[data-logo]").forEach((e) => {
      if (logo && !e.firstElementChild) e.appendChild(logo.cloneNode(true));
    });
    root.querySelectorAll("[data-px]").forEach((e) => {
      const rows = DRAW[e.dataset.px];
      if (!rows || e.firstElementChild) return;
      e.innerHTML = `<svg viewBox="0 0 ${rows[0].length} ${rows.length}" shape-rendering="crispEdges" aria-hidden="true"><path class="px-ink" d="${path(rows)}"/></svg>`;
    });
  }
  window.Pixel = { fill };
  fill();
})();
