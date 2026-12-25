import type {
  NotificationEvent,
  RawNotificationEvent,
  RawScanEvent,
  ScanEvent,
} from "./types";

export function decodeBase64(encoded: string): Uint8Array {
  if (encoded.length === 0) return new Uint8Array(0);
  const binary = atob(encoded);
  const bytes = new Uint8Array(binary.length);
  for (let i = 0; i < binary.length; i += 1) {
    bytes[i] = binary.charCodeAt(i);
  }
  return bytes;
}

export function encodeBase64(bytes: Uint8Array): string {
  if (bytes.length === 0) return "";
  let binary = "";
  const chunkSize = 0x8000;
  for (let i = 0; i < bytes.length; i += chunkSize) {
    binary += String.fromCharCode(...bytes.subarray(i, i + chunkSize));
  }
  return btoa(binary);
}

export function decodeScanEvent(raw: RawScanEvent): ScanEvent {
  if (raw.kind === "ended") return raw;
  const decoded: Extract<ScanEvent, { kind: "advertisement" }> = {
    kind: "advertisement",
    peripheral: raw.peripheral,
    rssi: raw.rssi,
    name: raw.name,
    services: raw.services,
  };
  if (raw.manufacturerData !== undefined) {
    decoded.manufacturerData = raw.manufacturerData.map((item) => ({
      companyId: item.companyId,
      payload: decodeBase64(item.payload),
    }));
  }
  if (raw.serviceData !== undefined) {
    decoded.serviceData = raw.serviceData.map((item) => ({
      serviceUuid: item.serviceUuid,
      payload: decodeBase64(item.payload),
    }));
  }
  if (raw.connectable !== undefined) {
    decoded.connectable = raw.connectable;
  }
  return decoded;
}

export function decodeNotificationEvent(raw: RawNotificationEvent): NotificationEvent {
  if (raw.kind === "ended") return raw;
  return {
    ...raw,
    value: decodeBase64(raw.value),
  };
}

export function bytesView(raw: unknown): Uint8Array {
  return decodeBase64((raw as { value: string }).value);
}
