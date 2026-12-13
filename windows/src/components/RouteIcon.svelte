<!-- The route to a peer: Wi-Fi, Bluetooth, LoRa or the mesh. -->
<script lang="ts">
  import type { RouteKind } from '../lib/types'
  import { routeColor } from '../lib/format'
  import Icon from './Icon.svelte'
  let { route, size = 18 }: { route: RouteKind; size?: number } = $props()
</script>

<span style="color:{routeColor(route)};display:inline-flex">
  <Icon name={route === 'bluetooth' ? 'bluetooth' : route === 'lora' ? 'antenna' : route === 'wifi' ? 'wifi' : 'mesh'} {size} />
</span>
