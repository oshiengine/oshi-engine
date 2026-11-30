// Estimate of the engine clock, so times shown match the ones the engine
// stores and every open tab starts a motion at the same moment. Samples
// come from ping/pong on the event stream; the one with the smallest round
// trip of the last five wins.

interface Sample {
  rtt: number;
  offset: number;
}

const samples: Sample[] = [];
let offset = 0;
let synced = false;

export function addPong(t: number, server: number) {
  const now = Date.now();
  const rtt = now - t;
  if (!(rtt >= 0) || !Number.isFinite(server)) return;
  samples.push({ rtt, offset: server + rtt / 2 - now });
  while (samples.length > 5) samples.shift();
  offset = samples.reduce((a, b) => (b.rtt < a.rtt ? b : a)).offset;
  synced = true;
}

/** A rough start from a `server_now` the engine sent, until pongs arrive. */
export function seed(serverIso: string, sentAt: number) {
  if (synced) return;
  const server = Date.parse(serverIso);
  if (Number.isFinite(server)) offset = server + (Date.now() - sentAt) / 2 - Date.now();
}

export function serverNow(): number {
  return Date.now() + offset;
}

/** Milliseconds until `iso` on the engine clock (negative when past). */
export function msUntil(iso: string): number {
  return Date.parse(iso) - serverNow();
}
