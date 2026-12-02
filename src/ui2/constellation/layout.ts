import type { GraphNode } from "./types.js";

export const MAP_WIDTH = 760;
export const MAP_HEIGHT = 500;
/** Items beyond this many (best connected first) are drawn without a text label. */
export const MAP_LABEL_LIMIT = 40;
const SIDE_MARGIN = 64;
const TOP_MARGIN = 44;
const BOTTOM_MARGIN = 60;
const RING_CAPACITY = (ring: number): number => 6 * ring;

export interface NodePlacement {
  x: number;
  y: number;
  r: number;
}

/** Circle radius from the number of links: 10..22 px, never trusted for meaning. */
export function nodeRadius(degree: number): number {
  const clamped = Math.max(0, Math.min(12, Math.floor(degree)));
  return 10 + clamped;
}

/** How many concentric rings a cluster of `size` items needs (the best item sits in the middle). */
function ringsFor(size: number): number {
  let rings = 0;
  let placed = 1;
  while (placed < size) {
    rings += 1;
    placed += RING_CAPACITY(rings);
  }
  return rings;
}

/**
 * Deterministic layout without simulation. Each topic gets its own cell of a
 * grid; inside a cell its best connected item sits in the middle and the rest
 * on evenly spaced elliptical rings around it, sized to the cell so labels
 * stay readable. The same input always yields the same picture, so
 * screenshots, tests and keyboard order stay stable. At most 120 nodes (the
 * backend bound).
 */
export function layoutNodes(nodes: readonly GraphNode[]): Map<string, NodePlacement> {
  const placements = new Map<string, NodePlacement>();
  const groups = new Map<string, GraphNode[]>();
  for (const node of nodes) {
    const list = groups.get(node.topic_slug) ?? [];
    list.push(node);
    groups.set(node.topic_slug, list);
  }
  const order = [...groups.keys()].sort((a, b) => a.localeCompare(b));
  const count = order.length;
  const cols = count <= 1 ? 1 : count <= 4 ? 2 : count <= 9 ? 3 : 4;
  const rows = Math.max(1, Math.ceil(count / cols));
  const areaW = MAP_WIDTH - 2 * SIDE_MARGIN;
  const areaH = MAP_HEIGHT - TOP_MARGIN - BOTTOM_MARGIN;
  const cellW = areaW / cols;
  const cellH = areaH / rows;
  order.forEach((slug, index) => {
    const members = (groups.get(slug) ?? []).slice().sort(
      (a, b) => b.degree - a.degree || a.key.localeCompare(b.key),
    );
    const col = index % cols;
    const row = Math.floor(index / cols);
    const centerX = SIDE_MARGIN + cellW * (col + 0.5);
    const centerY = TOP_MARGIN + cellH * (row + 0.5);
    const rings = ringsFor(members.length);
    const stepX = rings === 0 ? 0 : Math.min(140, Math.max(0, cellW / 2 - 12) / rings);
    const stepY = rings === 0 ? 0 : Math.min(104, Math.max(0, cellH / 2 - 34) / rings);
    let cursor = 0;
    for (let ring = 0; cursor < members.length; ring += 1) {
      const capacity = ring === 0 ? 1 : RING_CAPACITY(ring);
      const inRing = members.slice(cursor, cursor + capacity);
      inRing.forEach((node, i) => {
        // Rotate alternate rings by half a step so neighbours do not line up.
        const turn = ring === 0 ? 0 : (i + (ring % 2 === 0 ? 0.5 : 0)) / inRing.length;
        const theta = turn * Math.PI * 2 - Math.PI / 2 + Math.PI / 6;
        const x = centerX + Math.cos(theta) * ring * stepX;
        const y = centerY + Math.sin(theta) * ring * stepY;
        placements.set(node.key, {
          x: Math.round(Math.min(MAP_WIDTH - 24, Math.max(24, x)) * 10) / 10,
          y: Math.round(Math.min(MAP_HEIGHT - 40, Math.max(32, y)) * 10) / 10,
          r: nodeRadius(node.degree),
        });
      });
      cursor += inRing.length;
    }
  });
  return placements;
}
