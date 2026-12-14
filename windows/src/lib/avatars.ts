// Profile icons, the same tables as the Mac and Android apps: a value of 1 + icon * 16 + colour
// (icon 0–15, colour 0–9); 0 = not set, which keeps each place's default look.
import type { IconName } from '../components/Icon.svelte'

export const AVATAR_ICONS: { icon: IconName; label: string }[] = [
  { icon: 'person', label: 'Person' },
  { icon: 'star', label: 'Star' },
  { icon: 'heart', label: 'Heart' },
  { icon: 'bolt', label: 'Bolt' },
  { icon: 'leaf', label: 'Leaf' },
  { icon: 'flame', label: 'Flame' },
  { icon: 'mountain', label: 'Mountain' },
  { icon: 'tent', label: 'Tent' },
  { icon: 'bicycle', label: 'Bicycle' },
  { icon: 'car', label: 'Car' },
  { icon: 'boat', label: 'Boat' },
  { icon: 'plane', label: 'Plane' },
  { icon: 'medical', label: 'Medical' },
  { icon: 'shieldFilled', label: 'Shield' },
  { icon: 'broadcast', label: 'Antenna' },
  { icon: 'house', label: 'House' },
]

export const AVATAR_COLORS: { color: string; label: string }[] = [
  { color: '#0A84FF', label: 'Blue' },
  { color: '#30B0C7', label: 'Teal' },
  { color: '#34C759', label: 'Green' },
  { color: '#FFCC00', label: 'Yellow' },
  { color: '#FF9500', label: 'Orange' },
  { color: '#FF3B30', label: 'Red' },
  { color: '#FF2D55', label: 'Pink' },
  { color: '#AF52DE', label: 'Purple' },
  { color: '#A2845E', label: 'Brown' },
  { color: '#8E8E93', label: 'Grey' },
]

/** The icon and colour indexes of a value, or null when it isn't set (or is out of range). */
export function avatarParts(value: number | null | undefined): { icon: number; color: number } | null {
  if (!value || value < 1) return null
  const icon = Math.floor((value - 1) / 16)
  const color = (value - 1) % 16
  return icon < AVATAR_ICONS.length && color < AVATAR_COLORS.length ? { icon, color } : null
}

export const avatarValue = (icon: number, color: number) => 1 + icon * 16 + color
