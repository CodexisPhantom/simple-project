# ADR-0040: PolyForm Noncommercial, and a license from the owners for commercial use

## Status
Accepted. Replaces [ADR-0004](0004-license.md).

## Context
The owners make and maintain SixM, and want a share when somebody makes money with it. The GPL cannot carry
such a condition: it lets everybody sell the program and run it for money. No code of a GPL project is in
SixM: [`THIRD_PARTY_NOTICES.md`](../../../THIRD_PARTY_NOTICES.md) lists MIT and CC BY 4.0 only. Slint, the
only dependency that offered us the GPL, also has a royalty-free license for desktop programs.

## Decision
SixM is under the [PolyForm Noncommercial License 1.0.0](../../../LICENSE): everybody may read, use, change
and share it for any purpose that is not commercial. For a commercial purpose they need a license from the
owners, who set its terms with each of them.

## Consequences
- The code stays public to read, but SixM is not "open source" as the Open Source Initiative defines it. We say
  "source-available".
- **Code of larp, its forks and every other GPL project can no longer be copied.** They stay programs of
  their own that the user installs. Reading them for facts is fine.
- Slint is used under its royalty-free license, which asks for the `AboutSlint` mark: it is in the settings of the
  launcher, and must stay there.
- Everybody whose code comes in has to let the owners license it commercially. An agreement for that is
  needed before the first contribution from outside.
- Nothing in the program checks this. It is a rule of law, not a switch.
- What "commercial" means for a server with donations or a shop is for the owners to say in public, before
  operators ask. A lawyer has to read this decision before the first commercial license is sold.

## Alternatives rejected
- GPL-3.0-or-later with a request to contact the owners: a request binds nobody.
- A license of our own with a fixed 10 %: nobody knows it, and no lawyer has tested it. The share belongs in the
  contract with each operator.
- Business Source License 1.1: turns into an open license after four years at the latest.
- CC BY-NC: Creative Commons itself advises against its licenses for software.
