<!-- Sonar-style map of the mesh (the Mac's MeshMapView): hop rings around this PC, each peer on a
     dotted line to the node before it on its route, a sweep that pings each peer as it passes.
     Click a peer to chat; right-click for its info. -->
<script lang="ts">
  import { app } from '../lib/app.svelte'
  import { routeColor } from '../lib/format'
  import { geometry, initials, layout, NODE_RADIUS, ringFraction, SELF_RADIUS } from '../lib/meshLayout'
  import type { PeerInfo } from '../lib/types'
  import ProfileAvatar from './ProfileAvatar.svelte'

  /** Seconds per sweep. */
  const PERIOD = 4

  let width = $state(0)
  let height = $state(0)
  let sweep = $state<number | null>(null)

  const peers = $derived(app.sortedPeers)
  const nodes = $derived(layout(peers))
  const g = $derived(geometry(width, height, nodes))
  const direct = $derived(peers.filter((p) => p.status.isDirect).length)
  const summary = $derived(
    peers.length === 0
      ? 'No peers in range yet'
      : `${peers.length} reachable ${peers.length === 1 ? 'peer' : 'peers'} · ${direct} direct`,
  )
  const hasBluetooth = $derived(peers.some((p) => p.status.route === 'bluetooth'))
  const hasLora = $derived(peers.some((p) => p.slowRoute))

  $effect(() => {
    if (matchMedia('(prefers-reduced-motion: reduce)').matches) return
    let frame = 0
    let last = 0
    const tick = (t: number) => {
      if (t - last >= 1000 / 30) {
        last = t
        sweep = ((t / 1000) % PERIOD) / PERIOD * 360
      }
      frame = requestAnimationFrame(tick)
    }
    frame = requestAnimationFrame(tick)
    return () => cancelAnimationFrame(frame)
  })

  type Line = { d: string; kind: 'route' | 'bluetooth' | 'lora' }
  const lines = $derived.by(() => {
    const slow = new Map(nodes.map((n) => [n.peer.peerId, n.peer.slowRoute]))
    const out: Line[] = []
    for (const n of nodes) {
      const to = g.points.get(n.peer.peerId)
      if (!to) continue
      const from = (n.parentId && g.points.get(n.parentId)) || g.center
      // Bluetooth links to this PC in indigo; the hop where a route crosses LoRa in amber.
      if (n.peer.status.route === 'bluetooth') {
        out.push({ d: `M${g.center.x},${g.center.y}L${to.x},${to.y}`, kind: 'bluetooth' })
      } else if (n.peer.status.route === 'lora' || (n.peer.slowRoute && n.parentId && slow.get(n.parentId) === false)) {
        out.push({ d: `M${from.x},${from.y}L${to.x},${to.y}`, kind: 'lora' })
      } else {
        out.push({ d: `M${from.x},${from.y}L${to.x},${to.y}`, kind: 'route' })
      }
    }
    return out
  })

  const lineColor = { route: 'var(--accent)', bluetooth: 'var(--route-bluetooth)', lora: 'var(--route-lora)' }
  const lineOpacity = { route: 0.55, bluetooth: 0.8, lora: 0.85 }

  /** A ping ring that spreads out as the sweep passes a peer: [radius, opacity]. */
  function ping(angle: number, s: number): [number, number] | null {
    const since = ((((s - angle) % 360) + 360) % 360) / 360
    const k = Math.pow(1 - since, 3)
    if (k <= 0.02) return null
    return [NODE_RADIUS + 3 + 14 * (1 - k), 0.55 * k]
  }

  const ringLabel = (r: number) => (r === 1 ? '1 hop' : `${r} hops`)
  const labelAngle = (-38 * Math.PI) / 180
  const rad = (deg: number) => (deg * Math.PI) / 180

  function info(e: MouseEvent, p: PeerInfo) {
    e.preventDefault()
    app.infoPeer = p.peerId
  }
</script>

<div class="map">
  <header class="head">
    <h1 class="subtitle">Mesh Map</h1>
    <div class="secondary">{summary}</div>
  </header>

  <div class="stage" bind:clientWidth={width} bind:clientHeight={height}>
    {#if width > 0}
      {#if sweep !== null}
        <div class="sweep" style="left:{g.center.x - g.outer}px;top:{g.center.y - g.outer}px;width:{g.outer * 2}px;height:{g.outer * 2}px;
          background:conic-gradient(from {sweep + 90}deg, transparent 0%, transparent 82%, color-mix(in srgb, var(--accent) 16%, transparent) 100%)"></div>
      {/if}
      <svg {width} {height} aria-hidden="true">
        {#each Array.from({ length: g.rings }, (_, i) => i + 1) as ring}
          {@const r = g.outer * ringFraction(ring, g.rings)}
          <circle cx={g.center.x} cy={g.center.y} {r} class="ring" />
          <text x={g.center.x + Math.cos(labelAngle) * r + 4} y={g.center.y + Math.sin(labelAngle) * r - 4} class="ring-label">{ringLabel(ring)}</text>
        {/each}
        {#if sweep !== null}
          <line x1={g.center.x} y1={g.center.y} x2={g.center.x + Math.cos(rad(sweep)) * g.outer} y2={g.center.y + Math.sin(rad(sweep)) * g.outer}
            stroke="var(--accent)" stroke-opacity="0.45" stroke-width="1.5" />
        {/if}
        {#each lines as l}
          <path d={l.d} stroke={lineColor[l.kind]} stroke-opacity={lineOpacity[l.kind]} class="route" />
        {/each}
        {#if sweep !== null}
          {#each nodes as n (n.peer.peerId)}
            {@const p = g.points.get(n.peer.peerId)}
            {@const ring = ping(n.angle, sweep)}
            {#if p && ring}
              <circle cx={p.x} cy={p.y} r={ring[0]} fill="none" stroke={routeColor(n.peer.status.route)} stroke-opacity={ring[1]} stroke-width="2" />
            {/if}
          {/each}
        {/if}
      </svg>

      <div class="self" style="left:{g.center.x}px;top:{g.center.y}px;width:{SELF_RADIUS * 2}px;height:{SELF_RADIUS * 2}px"
        title={app.identity?.displayName ?? 'This PC'}>
        <ProfileAvatar value={app.avatar} size={SELF_RADIUS * 2 - 9}>You</ProfileAvatar>
      </div>
      {#if nodes.length === 0}
        <div class="looking secondary" style="left:{g.center.x}px;top:{g.center.y + SELF_RADIUS + 14}px">Looking for peers…</div>
      {/if}

      <!-- Labels first, so a crowded label never covers a node. -->
      {#each nodes as n (n.peer.peerId)}
        {@const p = g.points.get(n.peer.peerId) ?? g.center}
        {@const beside = g.labelBeside.has(n.peer.peerId)}
        {@const w = beside ? 116 : g.labelWidths.get(n.peer.peerId) ?? 116}
        <div class="label" class:beside
          style="width:{w}px;left:{beside ? p.x + NODE_RADIUS + 6 : p.x - w / 2}px;top:{beside ? p.y : p.y + NODE_RADIUS + 6}px">
          <div class="caption body-strong ellipsis">{n.peer.displayName}</div>
          <div class="caption secondary ellipsis">{n.peer.status.mapCaption}</div>
        </div>
      {/each}
      {#each nodes as n (n.peer.peerId)}
        {@const p = g.points.get(n.peer.peerId) ?? g.center}
        {@const unread = app.unread[n.peer.peerId] ?? 0}
        <button class="node" style="left:{p.x}px;top:{p.y}px;width:{NODE_RADIUS * 2}px;height:{NODE_RADIUS * 2}px;border-color:{routeColor(n.peer.status.route)}"
          title="{n.peer.displayName} · {n.peer.status.mapCaption}. Click to chat."
          aria-label="{n.peer.displayName}, {n.peer.status.mapCaption}"
          onclick={() => app.open(n.peer.peerId)} oncontextmenu={(e) => info(e, n.peer)}>
          <ProfileAvatar value={n.peer.avatar} size={NODE_RADIUS * 2 - 7}>{initials(n.peer.displayName)}</ProfileAvatar>
          {#if unread}<span class="info-badge critical badge">{unread}</span>{/if}
        </button>
      {/each}
    {/if}
  </div>

  <footer class="legend caption">
    <span class="key"><span class="dot" style="border-color:var(--route-wifi)"></span>Direct</span>
    {#if hasBluetooth}<span class="key"><span class="dot" style="border-color:var(--route-bluetooth)"></span>Bluetooth</span>{/if}
    {#if hasLora}<span class="key"><span class="dot" style="border-color:var(--route-lora)"></span>LoRa</span>{/if}
    <span class="key"><span class="dot" style="border-color:var(--route-mesh)"></span>Via relay</span>
    <span class="key"><svg width="22" height="10"><path d="M1,5L21,5" stroke="var(--accent)" stroke-opacity="0.6" class="route" /></svg>Route messages take</span>
    <span class="spacer"></span>
    <span class="secondary">Click a peer to chat</span>
  </footer>
</div>

<style>
  .map {
    height: 100%;
    display: flex;
    flex-direction: column;
  }
  .head {
    padding: 20px 24px 0;
  }
  h1 { margin: 0; }
  .stage {
    position: relative;
    flex: 1;
    min-height: 0;
    overflow: hidden;
  }
  svg { position: absolute; inset: 0; }
  .sweep {
    position: absolute;
    border-radius: 50%;
    pointer-events: none;
  }
  .ring {
    fill: none;
    stroke: var(--divider);
    stroke-width: 1;
  }
  .ring-label {
    font-size: 10px;
    fill: var(--text-3);
  }
  .route {
    fill: none;
    stroke-width: 2;
    stroke-linecap: round;
    stroke-dasharray: 4 5;
  }
  .self, .node {
    position: absolute;
    transform: translate(-50%, -50%);
    display: grid;
    place-items: center;
    border-radius: 50%;
    background: var(--dialog);
    font-weight: 700;
  }
  .self {
    border: 2.5px solid var(--accent);
    color: var(--accent-text);
    font-size: 13px;
  }
  .node {
    border: 2.5px solid;
    color: var(--text);
    font: 700 15px/1 var(--font);
    padding: 0;
    cursor: pointer;
  }
  .node:hover { background: var(--flyout); box-shadow: var(--shadow-flyout); }
  .node:focus-visible { outline: 2px solid var(--text); outline-offset: 2px; }
  .badge {
    position: absolute;
    top: -6px;
    right: -10px;
  }
  .looking {
    position: absolute;
    transform: translateX(-50%);
  }
  .label {
    position: absolute;
    text-align: center;
    pointer-events: none;
    /* A halo in the background colour, as on a map, so lines and the sweep don't run through it. */
    text-shadow: 0 0 2px var(--solid-bg), 0 0 3px var(--solid-bg), 0 0 4px var(--solid-bg);
  }
  .label.beside {
    text-align: left;
    transform: translateY(-50%);
  }
  .legend {
    display: flex;
    align-items: center;
    gap: 16px;
    padding: 12px 24px;
  }
  .key { display: inline-flex; align-items: center; gap: 6px; }
  .dot { width: 10px; height: 10px; border-radius: 50%; border: 2px solid; }
  .spacer { flex: 1; }
</style>
