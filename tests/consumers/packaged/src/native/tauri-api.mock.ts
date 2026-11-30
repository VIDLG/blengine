// The guest package imports the Tauri API at module load. There is no Tauri runtime here, and the
// point of the lane is not to invoke anything: it is that the packed module *loads* and exposes
// the same constants a window would read. `invoke`/`listen` are the only two imports to satisfy.
export const invoke = async (command: string): Promise<never> => {
  throw new Error(`invoke(${command}) has no Tauri runtime in this lane`)
}

export const listen = async (): Promise<() => void> => {
  throw new Error('listen has no Tauri runtime in this lane')
}

export type UnlistenFn = () => void
