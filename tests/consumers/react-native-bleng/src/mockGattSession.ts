import type { BlengGattSession } from '@blengine/react-native-bleng'

// Scene probes supply just the service fields they read. Keep the session methods fully typed.
export function mockGattSession<Service>(
  services: Service[],
): Omit<BlengGattSession, 'services'> & { readonly services: Service[] } {
  return {
    services,
    sameSession(other) { return other === this },
    awaitInvalidated: jest.fn<Promise<void>, [number?]>(() => new Promise<void>(() => {})),
  }
}
