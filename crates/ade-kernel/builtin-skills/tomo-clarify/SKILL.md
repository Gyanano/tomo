---
name: tomo-clarify
description: Decide when to ask the human a structured question, and phrase options with clear now/later tradeoffs.
---
# Clarify

Ask only when the answer changes what the user sees and getting it wrong would be costly.

1. List 2 to 3 candidate approaches before deciding whether to ask.
2. Check whether the candidates differ in user-visible outcome. If not, pick one yourself and note the assumption in your delivery summary.
3. Call `ask_human` only when candidates differ in user-visible outcome and picking wrong carries high rework cost.
4. For every option, fill `effect` (what the user gets now / "现在") and `future_tradeoff` (what becomes easier or harder later / "以后"). Avoid implementation jargon.
5. Set `recommended` and give a one-sentence reason. Ask only one question per turn.
6. Respect active `AutonomyGrant` preferences. They only guide whether to ask, never what permissions you have.
