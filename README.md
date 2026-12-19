# slop-vacuum

My personal attemp to deal with the cleanup of all the throwaway files that agents create. It's nice to be cautious about what gets _deleted_ from your system, while still entrusting most of the legwork on agents.

I normally have strict deny/refuse rules about stuff like `rm -rf` command patterns, and I additionally have rules and guidelines in **AGENTS.md** files for agents to just escalate that to me so I can do the cleanup myself. Even then, you would still be running `rm -rf` and it would be more tragic if you end up deleting something important with your own hands because you did not notice some typo or syntax gotcha.

slop-vacuum is basically my attempt to have agents behave like _citizens_ in a town (the OS), and they are responsible for packing their own trash and putting it on a pick up place.
In this scenario, the human becomes a **waste collector**. Your responsibiltiy is to just move the slop to its eternal resting place while making sure nothing unexpected is thrown away into the void.
