// Estimate of the engine clock from ping/pong on the event stream, so the
// times on new bubbles match the ones the engine stores. The sample with
// the smallest round trip of the last five wins.

interface Sample {
  rtt: number;
  offset: number;
}

const samples: Sample[] = [];
let offset = 0;

export function addPong(t: number, server: number) {
  const now = Date.now();
  const rtt = now - t;
  if (!(rtt >= 0) || !Number.isFinite(server)) return;
  samples.push({ rtt, offset: server + rtt / 2 - now });
  while (samples.length > 5) samples.shift();
  offset = samples.reduce((a, b) => (b.rtt < a.rtt ? b : a)).offset;
}

export function serverNow(): number {
  return Date.now() + offset;
}
