/**
 * The plain-JS stand-in for the generated owner-created base surface (`BlengObject`).
 *
 * The ubrn slice returns JS objects, and the public `specs/*.ts` interfaces extend `BlengObject`.
 * These four members are the whole base surface (`name`, `toString`, `equals`, `dispose`), so a
 * facade that supplies them is structurally valid without a cast. A JS value cannot be a native
 * object, so `equals` is identity and `dispose` has nothing native of its own to release: the
 * generated capability it wraps is owned by Rust.
 */
export abstract class FacadeObject {
  abstract readonly name: string

  toString(): string {
    return this.name
  }

  equals(other: unknown): boolean {
    return other === this
  }

  dispose(): void {
    // JS-owned facade: the wrapped generated capability is released by Rust, not by this object.
  }
}
