/**
 * The one display name the dashboard shows.
 *
 * Kept in one place so the heading and the document title cannot drift; the Tauri window sets its
 * own title from `tauri.conf.json` (`productName`), which the host tools read instead of a literal.
 */
export const PRODUCT_NAME = "BLEngine";
