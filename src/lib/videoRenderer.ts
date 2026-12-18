import { parseVideoPacket } from "./videoPacket";
import type { StreamInfo } from "@/types";

/** Too many undecoded frames means the decoder fell behind; skip to the next keyframe. */
const MAX_QUEUE = 6;

/**
 * Decodes the H.264 Annex-B stream with WebCodecs (hardware-accelerated in WebView2)
 * and paints frames onto a canvas.
 */
export class VideoRenderer {
  private decoder: VideoDecoder | null = null;
  private waitingForKey = true;
  private rendered = 0;
  private readonly ctx: CanvasRenderingContext2D | null;

  constructor(
    private readonly canvas: HTMLCanvasElement,
    private readonly onError: (message: string) => void,
    private readonly onNeedKeyframe: () => void,
  ) {
    this.ctx = canvas.getContext("2d", { alpha: false, desynchronized: true });
  }

  static isSupported(): boolean {
    return typeof window !== "undefined" && "VideoDecoder" in window;
  }

  async configure(info: StreamInfo): Promise<void> {
    const base: VideoDecoderConfig = {
      codec: info.codec,
      codedWidth: info.width,
      codedHeight: info.height,
      optimizeForLatency: true,
    };
    let config: VideoDecoderConfig = { ...base, hardwareAcceleration: "prefer-hardware" };
    if (!(await VideoDecoder.isConfigSupported(config)).supported) {
      config = base;
      if (!(await VideoDecoder.isConfigSupported(config)).supported) {
        throw new Error(`This system cannot decode ${info.codec}`);
      }
    }
    this.close();
    this.canvas.width = info.width;
    this.canvas.height = info.height;
    this.decoder = new VideoDecoder({
      output: (frame) => this.draw(frame),
      error: (e) => {
        this.onError(e.message);
        this.waitingForKey = true;
      },
    });
    this.decoder.configure(config);
    this.waitingForKey = true;
    this.onNeedKeyframe();
  }

  push(buffer: ArrayBuffer): void {
    const decoder = this.decoder;
    const packet = parseVideoPacket(buffer);
    if (!decoder || decoder.state !== "configured" || !packet) return;
    if (this.waitingForKey && !packet.keyframe) return;
    if (decoder.decodeQueueSize > MAX_QUEUE && !packet.keyframe) {
      this.waitingForKey = true;
      this.onNeedKeyframe();
      return;
    }
    this.waitingForKey = false;
    decoder.decode(
      new EncodedVideoChunk({ type: packet.keyframe ? "key" : "delta", timestamp: packet.ptsUs, data: packet.data }),
    );
  }

  /** Frames painted since the previous call. */
  takeRendered(): number {
    const n = this.rendered;
    this.rendered = 0;
    return n;
  }

  close(): void {
    if (this.decoder && this.decoder.state !== "closed") this.decoder.close();
    this.decoder = null;
  }

  private draw(frame: VideoFrame): void {
    try {
      this.ctx?.drawImage(frame, 0, 0, this.canvas.width, this.canvas.height);
      this.rendered += 1;
    } finally {
      frame.close();
    }
  }
}
