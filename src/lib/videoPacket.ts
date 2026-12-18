/** Header written by src-tauri/src/commands/preview.rs: flags(1) + reserved(3) + pts µs (i64 LE). */
export const FRAME_HEADER_LEN = 12;

export interface VideoPacket {
  keyframe: boolean;
  ptsUs: number;
  data: Uint8Array;
}

export function parseVideoPacket(buffer: ArrayBuffer): VideoPacket | null {
  if (buffer.byteLength <= FRAME_HEADER_LEN) return null;
  const view = new DataView(buffer);
  const flags = view.getUint8(0);
  const ptsUs = Number(view.getBigInt64(4, true));
  return { keyframe: (flags & 1) === 1, ptsUs, data: new Uint8Array(buffer, FRAME_HEADER_LEN) };
}
