import KrakenProofs.Value
import KrakenProofs.Lang
import KrakenProofs.World
import KrakenProofs.Check
import KrakenProofs.Examples
import KrakenProofs.TwoParts
import KrakenProofs.Lists
import KrakenProofs.Slices
import KrakenProofs.Channels
import KrakenProofs.Invariant
import KrakenProofs.Steps
import KrakenProofs.Frames
import KrakenProofs.Eval
import KrakenProofs.Expr
import KrakenProofs.Fields
import KrakenProofs.Soundness
import KrakenProofs.Auto
import KrakenProofs.Closing
import KrakenProofs.Order
import KrakenProofs.Unnamed
import KrakenProofs.MovedOut
import KrakenProofs.MovedFields
import KrakenProofs.ElseBlocks
import KrakenProofs.FnValues
import KrakenProofs.Traits
import KrakenProofs.Tasks
import Lean.Elab.Command

/-! The examples have types and function pairs of their own (`Examples.instDefs`). A result about all programs must not
depend on those, or it would only hold for programs like the examples. The build stops here if one does. -/
open Lean in
run_cmd do
  let env ← getEnv
  let bad := env.constants.fold (init := #[]) fun (l : Array Name) (n : Name) (c : ConstantInfo) =>
    if (`Kraken).isPrefixOf n && !(`Kraken.Examples).isPrefixOf n && c.type.getUsedConstants.contains ``Kraken.Examples.instDefs
    then l.push n else l
  unless bad.isEmpty do throwError "only about the types of the examples, add `[Defs]`: {bad}"
