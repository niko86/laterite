// The native addon — the Node analog of laterite-py's `_laterite_native`.
//
// `#native` is a package subpath-import (see package.json `imports`) resolving to
// the napi-rs-generated CJS loader (`./index.js`, which picks the right
// per-platform `.node`) + its types (`./index.d.ts`). Using the subpath import
// rather than a relative `../index.js` keeps this seam stable through bundling —
// the compiled dist resolves `#native` the same way the source does.
export {
  version,
  engineVersion,
  engineFingerprint,
  parseArrow,
  runCheck,
  fixFile,
  listRules,
  resolveDict,
  editions,
  typeClashModes,
  missingTranModes,
  dictRowsModes,
  rowOrderModes,
  codeCaseModes,
  dateMismatchModes,
  fallbackEdition,
  resolveEncodingLabel,
  cliEncodingRefusal,
  registryDictionaryJson,
  registryAbbreviationsJson,
  registryAncestorChain,
  registryInheritedKeyNames,
  diff as nativeDiff,
  merge as nativeMerge,
  readGroupsRaw,
  renderReadCsv,
  renderReadJson,
  emitAgs4FromIpc,
  emitAgs4FromIpcUnchecked,
  Reading,
  Sidecar,
  canonicalType,
  displayHint,
  parseValue,
  dtMicrosForUnit,
  transportPack,
  transportUnpack,
  transportLock,
  transportUnlock,
  transportPackBytes,
  transportUnpackBytes,
  transportLockBytes,
  transportUnlockBytes,
  transportLevelRange,
  transportLogNRange,
  ags4ToExcel,
  excelToAgs4,
  ags4BytesToXlsx,
  xlsxBytesToAgs4,
} from "#native";
// Only the names `ts/` consumers actually import: `FixReport`,
// `MergeOutput`/`EmitResult` used to be re-exported here too and nothing ever
// imported them (knip, #866) — the napi-generated `index.d.ts` remains the
// declaration surface for the native shapes themselves.
export type {
  GroupMeta,
  Finding,
  ValidationReport,
  AppliedFix,
  SkippedRewrite,
  GroupIpc,
  PackStats,
  UnpackStats,
  ExcelStats,
  ExcelBytesResult,
} from "#native";
