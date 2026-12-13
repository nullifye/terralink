// Places peers for the sonar map, by the same rules as the Mac's and Android's MeshLayout: rings by
// hop count (1, 2, 3+) with this PC in the middle, and each peer on a line to the node before it
// on its route (`routeParent`). Every subtree gets a slice of the circle in proportion to its
// leaves, so branches don't cross.
import type { PeerInfo } from './types'

/** Rings drawn even when the mesh is shallower, and the most the core routes over. */
export const MIN_RINGS = 3
export const MAX_RINGS = 5
/** A peer's own children spread over at most this many degrees around it. */
const MAX_CHILD_SECTOR = 150

export const NODE_RADIUS = 20
export const SELF_RADIUS = 25

/** `parentId` null = drawn from this device; `angle` in degrees, 0 = east, clockwise. */
export interface MeshNode {
  peer: PeerInfo
  parentId: string | null
  ring: number
  angle: number
}

export const rings = (nodes: MeshNode[]) =>
  Math.min(Math.max(Math.max(0, ...nodes.map((n) => n.ring)), MIN_RINGS), MAX_RINGS)

/** Radius of `ring` (1-based) as a fraction of the outer ring; deeper meshes start closer in. */
export function ringFraction(ring: number, of: number): number {
  const inner = of <= MIN_RINGS ? 0.44 : 0.34
  return inner + ((1 - inner) * (ring - 1)) / Math.max(of - 1, 1)
}

export function layout(peers: PeerInfo[]): MeshNode[] {
  const byId = new Map(peers.map((p) => [p.peerId, p]))
  // Trust the parent only while it is a closer peer we can see: no cycles, no dangling lines.
  const parentOf = (p: PeerInfo): string | null => {
    const q = p.routeParent ? byId.get(p.routeParent) : undefined
    return q && q.hopCount < p.hopCount ? p.routeParent : null
  }
  const kids = new Map<string | null, PeerInfo[]>()
  for (const p of peers) {
    const k = parentOf(p)
    kids.set(k, [...(kids.get(k) ?? []), p])
  }
  const key = (p: PeerInfo) => `${p.displayName.toLowerCase()}\u0000${p.peerId}`
  for (const list of kids.values()) list.sort((a, b) => (key(a) < key(b) ? -1 : key(a) > key(b) ? 1 : 0))

  const leaves = new Map<string, number>()
  const weight = (p: PeerInfo): number => {
    const cached = leaves.get(p.peerId)
    if (cached !== undefined) return cached
    const w = Math.max(1, (kids.get(p.peerId) ?? []).reduce((s, c) => s + weight(c), 0))
    leaves.set(p.peerId, w)
    return w
  }

  const out: MeshNode[] = []
  const place = (parent: string | null, center: number, sector: number) => {
    const list = kids.get(parent)
    if (!list) return
    const total = list.reduce((s, p) => s + weight(p), 0)
    let start = center - sector / 2
    for (const p of list) {
      const span = (sector * weight(p)) / total
      const angle = start + span / 2
      out.push({ peer: p, parentId: parent, ring: Math.min(Math.max(p.hopCount, 1), MAX_RINGS), angle })
      place(p.peerId, angle, Math.min(span, MAX_CHILD_SECTOR))
      start += span
    }
  }
  const roots = kids.get(null) ?? []
  // Full circle, with the first direct peer on the left, so chains tend to run sideways where
  // labels have room.
  const rootTotal = roots.reduce((s, p) => s + weight(p), 0)
  const firstSpan = roots.length ? (360 * weight(roots[0])) / rootTotal : 0
  place(null, 360 - firstSpan / 2, 360)
  return out
}

/** "Clinic base" → "CB", "Aisyah" → "A". */
export function initials(name: string): string {
  const s = name.trim().split(/\s+/).slice(0, 2).map((w) => [...w][0]?.toUpperCase() ?? '').join('')
  return s || '?'
}

export interface Point {
  x: number
  y: number
}

/** Where everything sits for one view size. */
export interface MeshGeometry {
  center: Point
  outer: number
  rings: number
  points: Map<string, Point>
  /** Label width per peer: narrower only where another node is close. */
  labelWidths: Map<string, number>
  /** Peers above or below the middle get their label beside the node, not under it. */
  labelBeside: Set<string>
}

export function geometry(width: number, height: number, nodes: MeshNode[]): MeshGeometry {
  const center = { x: width / 2, y: height / 2 }
  const outer = Math.min(Math.max(60, Math.min(width, height) / 2 - NODE_RADIUS - 36), 340)
  const r = rings(nodes)
  const points = new Map<string, Point>()
  const labelBeside = new Set<string>()
  for (const n of nodes) {
    const a = (n.angle * Math.PI) / 180
    if (Math.abs(Math.sin(a)) > 0.6) labelBeside.add(n.peer.peerId)
    const rad = outer * ringFraction(n.ring, r)
    points.set(n.peer.peerId, { x: center.x + Math.cos(a) * rad, y: center.y + Math.sin(a) * rad })
  }
  const all = [...points.values(), center]
  const labelWidths = new Map<string, number>()
  for (const [id, p] of points) {
    const nearest = Math.min(Infinity, ...all.filter((q) => q !== p).map((q) => Math.hypot(q.x - p.x, q.y - p.y)))
    labelWidths.set(id, Math.min(Math.max(nearest - 8, 48), 116))
  }
  return { center, outer, rings: r, points, labelWidths, labelBeside }
}
