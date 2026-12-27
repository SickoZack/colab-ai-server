// Small pixel icons of the chat tiles, and the app logo repeated inside the pages (logo.js).
(() => {
  const DRAW = {
    news: ["########..", "#......#..", "#.####.###", "#......#.#", "#.####.#.#", "#......#.#", "#.####.#.#", "#......#.#", "##########"],
    search: ["..####....", ".#....#...", "#......#..", "#......#..", "#......#..", ".#....#...", "..####....", "......##..", ".......##.", "........##"],
    code: ["###########", "#.........#", "#.#.......#", "#..#......#", "#...#.....#", "#..#......#", "#.#..####.#", "#.........#", "###########"],
    chip: ["..#.#.#..", ".#######.", "##.....##", ".#.###.#.", "##.#.#.##", ".#.###.#.", "##.....##", ".#######.", "..#.#.#.."],
    key: [".####......", "##..##.....", "#....######", "#....#..#.#", "##..##..#.#", ".####......"],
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
    root.querySelectorAll("[data-px]").forEach((e) => {
      const rows = DRAW[e.dataset.px];
      if (!rows || e.firstElementChild) return;
      e.innerHTML = `<svg viewBox="0 0 ${rows[0].length} ${rows.length}" shape-rendering="crispEdges" aria-hidden="true"><path class="px-ink" d="${path(rows)}"/></svg>`;
    });
  }
  window.Pixel = { fill };
  fill();
})();
