/**
 * Vite `?raw` imports. Used by the single-parser guard test to read the
 * adapter sources as text without pulling in Node types (the frontend tsconfig
 * deliberately does not include them).
 */
declare module '*?raw' {
  const content: string;
  export default content;
}
