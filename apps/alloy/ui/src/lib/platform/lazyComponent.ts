/**
 * Caches a dynamic component `import()` so the chunk is fetched only on first use and retried if a
 * transient load error occurs.
 */
export function cachedImport<T>(loader: () => Promise<{ default: T }>): () => Promise<T> {
  let promise: Promise<T> | null = null;
  return () => {
    promise ??= loader()
      .then((mod) => mod.default)
      .catch((err: unknown) => {
        promise = null;
        throw err;
      });
    return promise;
  };
}
