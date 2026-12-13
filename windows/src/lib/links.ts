// Finds web links and email addresses in a message, for clickable text and "Copy link" items.
export interface Part { text: string; url?: string }

const pattern = /\b(https?:\/\/[^\s<>"]+[^\s<>".,;:!?)\]]|www\.[^\s<>"]+[^\s<>".,;:!?)\]]|[\w.+-]+@[\w-]+(?:\.[\w-]+)+)/gi

export function linkify(text: string): Part[] {
  const parts: Part[] = []
  let last = 0
  for (const m of text.matchAll(pattern)) {
    const i = m.index ?? 0
    if (i > last) parts.push({ text: text.slice(last, i) })
    const v = m[0]
    const url = v.includes('@') && !v.includes('://') ? `mailto:${v}` : v.startsWith('www.') ? `https://${v}` : v
    parts.push({ text: v, url })
    last = i + v.length
  }
  if (last < text.length) parts.push({ text: text.slice(last) })
  return parts
}
