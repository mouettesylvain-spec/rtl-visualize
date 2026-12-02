# 01 Architecture  _(DRAFT)_
```
 .sv files ──► rtlv-frontend ──(slang JSON per unique module)──► ModuleDb files (.rtlvdb, content-hashed, in .rtlv-cache/)
                                                                      │ link by hash
 rtlv-db (types, io, link) ◄──────────────────────────────────────────┘
        │
        ├─► rtlv-heur  (grouping: DB view → BundledView)
        ├─► rtlv-layout (BundledView → positioned layers)
        └─► rtlv-render + rtlv-app (wgpu scene + egui panels)  ;  rtlv-cli drives all
```
Crates depend only on `rtlv-db` (and app on render/layout/heur through their public APIs listed in contracts).
Concurrency: build is parallel per module (rayon); layout runs on a worker thread, results streamed to UI.
