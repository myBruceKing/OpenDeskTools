export type InvokeFunction = (command: string, args?: Record<string, unknown>) => Promise<unknown>;
export type ListenFunction = (
  event: string,
  handler: (event: { payload: unknown }) => void
) => Promise<() => void>;

export function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null;
}

export function pngBlob(value: unknown, invalidPayloadMessage: string): Blob {
  if (value instanceof ArrayBuffer) {
    return new Blob([value], { type: "image/png" });
  }
  if (value instanceof Uint8Array) {
    return new Blob([Uint8Array.from(value)], { type: "image/png" });
  }
  throw new Error(invalidPayloadMessage);
}
