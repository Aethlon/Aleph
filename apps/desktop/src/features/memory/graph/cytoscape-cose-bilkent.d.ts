// `cytoscape-cose-bilkent` ships no type declarations, and it is a **registrar**,
// not a layout definition: the bundle ends with
//
//   var register = function register(cytoscape) {
//     cytoscape('layout', 'cose-bilkent', _CoSELayout);
//   };
//   module.exports = register;
//
// The earlier declaration typed the default export as `unknown`, which typechecked
// against anything — so `cytoscape('use', 'cose-bilkent', coseBilkent)` compiled
// clean and registered nothing at runtime. Typing it as the registrar it actually
// is means a future mistake here fails the build instead of the panel.
declare module 'cytoscape-cose-bilkent' {
  /** Registers the layout on the cytoscape instance passed in. */
  const registerCoseBilkent: (cytoscape: unknown) => void;
  export default registerCoseBilkent;
}