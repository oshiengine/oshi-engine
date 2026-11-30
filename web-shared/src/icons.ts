// Stroke icons on a 24x24 grid, drawn with currentColor. Each part keeps
// its own paths, so a bundle only carries the icons it uses.

export function svgIcon(paths: string, cls = ""): SVGSVGElement {
  const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg");
  svg.setAttribute("viewBox", "0 0 24 24");
  svg.setAttribute("aria-hidden", "true");
  svg.setAttribute("class", `icon ${cls}`.trim());
  svg.innerHTML = paths;
  return svg;
}
