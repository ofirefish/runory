/** Rust stores profile timestamps as epoch-millisecond strings; tolerate ISO strings too. */
export function profileTimeMs(value: string | undefined): number {
  if (!value) return 0;
  const parsed = /^\d+$/.test(value) ? Number(value) : Date.parse(value);
  return Number.isFinite(parsed) ? parsed : 0;
}
