const MIN_EDGE = 144n;
const MAX_EDGE = 3840n;

export function outputSize(
  [ratioWidth, ratioHeight]: readonly [number, number],
  shortEdge: number,
): [width: number, height: number] | null {
  const isTall = ratioWidth < ratioHeight;
  const min = BigInt(isTall ? ratioWidth : ratioHeight);
  const max = BigInt(isTall ? ratioHeight : ratioWidth);
  if (min === 0n) return null;
  const nearestEven = (edge: bigint, num: bigint, den: bigint) =>
    2n * ((edge * num + den) / (2n * den));

  let short = BigInt(shortEdge);
  let long = nearestEven(short, max, min);
  if (long > MAX_EDGE) {
    long = MAX_EDGE;
    short = nearestEven(MAX_EDGE, min, max);
  }
  if (short < MIN_EDGE) return null;
  return isTall ? [Number(short), Number(long)] : [Number(long), Number(short)];
}
