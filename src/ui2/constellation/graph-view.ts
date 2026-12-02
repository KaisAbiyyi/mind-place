import type { Ui2I18nController } from "../i18n/index.js";
import { createUi2ListCard, createUi2ListRow } from "../ui-kit/index.js";
import { kindLabel, statusLabel } from "./labels.js";
import { layoutNodes, MAP_HEIGHT, MAP_LABEL_LIMIT, MAP_WIDTH } from "./layout.js";
import type { ConstellationGraph, GraphNode } from "./types.js";

const SVG_NS = "http://www.w3.org/2000/svg";

export interface GraphViewDeps {
  doc: Document;
  i18n: Ui2I18nController;
  onSelect(node: GraphNode, opener: HTMLElement): void;
}

export interface GraphView {
  element: HTMLElement;
  /** Marks the open item without re-rendering (keeps focus where it is). */
  select(key: string | null): void;
}

function svgEl<K extends keyof SVGElementTagNameMap>(doc: Document, tag: K): SVGElementTagNameMap[K] {
  return doc.createElementNS(SVG_NS, tag);
}

/** The map. Keyboard: every item is a button in layout order; Enter or Space opens it. */
export function createMapView(graph: ConstellationGraph, deps: GraphViewDeps): GraphView {
  const { doc, i18n } = deps;
  const placements = layoutNodes(graph.nodes);
  const svg = svgEl(doc, "svg");
  svg.setAttribute("class", "ui2-constellation-svg");
  svg.setAttribute("viewBox", `0 0 ${MAP_WIDTH} ${MAP_HEIGHT}`);
  svg.setAttribute("role", "group");
  svg.setAttribute("aria-label", i18n.t("constellation.map.label"));

  const edgeLayer = svgEl(doc, "g");
  for (const edge of graph.edges) {
    const a = placements.get(edge.from_key);
    const b = placements.get(edge.to_key);
    if (!a || !b) continue;
    const line = svgEl(doc, "line");
    line.setAttribute("class", edge.rel === "supersedes" ? "ui2-constellation-edge ui2-constellation-edge-replaced" : "ui2-constellation-edge");
    line.setAttribute("x1", String(a.x));
    line.setAttribute("y1", String(a.y));
    line.setAttribute("x2", String(b.x));
    line.setAttribute("y2", String(b.y));
    edgeLayer.append(line);
  }
  svg.append(edgeLayer);

  const buttons = new Map<string, SVGGElement>();
  const labelLayer = svgEl(doc, "g");
  labelLayer.setAttribute("class", "ui2-constellation-labels");
  labelLayer.setAttribute("aria-hidden", "true");
  const labelled = new Set(
    [...graph.nodes].sort((a, b) => b.degree - a.degree || a.key.localeCompare(b.key)).slice(0, MAP_LABEL_LIMIT).map((n) => n.key),
  );
  for (const node of graph.nodes) {
    const place = placements.get(node.key);
    if (!place) continue;
    const g = svgEl(doc, "g");
    g.setAttribute("class", `ui2-constellation-node${node.status === "superseded" ? " ui2-constellation-node-replaced" : ""}`);
    g.setAttribute("tabindex", "0");
    g.setAttribute("role", "button");
    g.setAttribute("aria-pressed", "false");
    const replaced = statusLabel(i18n.t, node.status);
    g.setAttribute(
      "aria-label",
      replaced ? `${node.title}. ${kindLabel(i18n.t, node.kind)}. ${replaced}` : `${node.title}. ${kindLabel(i18n.t, node.kind)}`,
    );
    const circle = svgEl(doc, "circle");
    circle.setAttribute("cx", String(place.x));
    circle.setAttribute("cy", String(place.y));
    circle.setAttribute("r", String(place.r));
    const hit = svgEl(doc, "title");
    hit.textContent = node.title;
    g.append(circle, hit);
    const open = () => deps.onSelect(node, g as unknown as HTMLElement);
    g.addEventListener("click", open);
    g.addEventListener("keydown", (event) => {
      if (event.key === "Enter" || event.key === " ") {
        event.preventDefault();
        open();
      }
    });
    buttons.set(node.key, g);
    svg.append(g);
    if (labelled.has(node.key)) {
      const label = svgEl(doc, "text");
      label.setAttribute("class", "ui2-constellation-label");
      label.setAttribute("data-node", String(graph.nodes.indexOf(node)));
      label.setAttribute("x", String(place.x));
      label.setAttribute("y", String(place.y + place.r + 15));
      label.setAttribute("text-anchor", "middle");
      label.textContent = node.title.length > 22 ? `${node.title.slice(0, 21)}…` : node.title;
      labelLayer.append(label);
    }
  }
  svg.append(labelLayer);

  const wrap = doc.createElement("div");
  wrap.className = "ui2-constellation-map";
  wrap.append(svg);
  return {
    element: wrap,
    select(key) {
      for (const [k, g] of buttons) g.setAttribute("aria-pressed", String(k === key));
      const active = key === null ? -1 : graph.nodes.findIndex((n) => n.key === key);
      for (const label of labelLayer.querySelectorAll("text")) {
        label.classList.toggle("ui2-constellation-label-active", label.getAttribute("data-node") === String(active));
      }
    },
  };
}

/** Same items as the map, as a plain list: the accessible and narrow-screen alternative. */
export function createListView(graph: ConstellationGraph, deps: GraphViewDeps): GraphView {
  const { doc, i18n } = deps;
  const rows = new Map<string, HTMLElement>();
  const built = graph.nodes.map((node) => {
    const row = createUi2ListRow(doc, {
      title: node.title,
      meta: i18n.t("constellation.item.meta", { kind: kindLabel(i18n.t, node.kind), topic: node.topic_name }),
      ...(node.status !== "active" ? { tag: { label: statusLabel(i18n.t, node.status) ?? "", tone: "muted" as const } } : {}),
      onClick: () => deps.onSelect(node, row),
    });
    row.setAttribute("aria-pressed", "false");
    rows.set(node.key, row);
    return row;
  });
  const card = createUi2ListCard(doc, built);
  card.setAttribute("role", "group");
  card.setAttribute("aria-label", i18n.t("constellation.list.label"));
  return {
    element: card,
    select(key) {
      for (const [k, row] of rows) row.setAttribute("aria-pressed", String(k === key));
    },
  };
}
