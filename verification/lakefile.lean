import Lake
open Lake DSL

package rustsetta_verification where
  leanOptions := #[
    ⟨`autoImplicit, false⟩,
    ⟨`relaxedAutoImplicit, false⟩
  ]

@[default_target]
lean_lib Rustsetta where
  srcDir := "."
  globs := #[.andSubmodules `Rustsetta]