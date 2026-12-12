# Ignition: flows

How the common questions go, step by step, with the names of the menus and dialogs as they are in the app. The diagrams are [Mermaid](https://mermaid.js.org), which GitHub draws.

## What starts by itself when I log in?

```mermaid
flowchart TD
    A["Open Ignition"] --> B["View › Hide Apple"]
    B --> C["View › You:<br/>only your own session"]
    C --> D["Starts column: at login, kept alive,<br/>every 5 min, daily at 03:15…"]
    D --> E["Select an item"]
    E --> F{"Want it?"}
    F -- "yes" --> G["Leave it"]
    F -- "no, my own launch agent" --> H["Disable…"]
    H --> I["Dialog names the label and program;<br/>Enable… undoes it"]
    F -- "no, something else" --> J["Reveal Definition:<br/>remove it with its app"]
```

## Is this item safe?

```mermaid
flowchart TD
    A["Select the item"] --> B["Signed by:<br/>Apple, App Store, a developer,<br/>ad hoc or unsigned"]
    B --> C{"Unsigned or<br/>unknown program?"}
    C -- "no" --> D["Probably what its app installed"]
    C -- "yes" --> E["Reveal Program"]
    E --> F{"Running?"}
    F -- "yes" --> G["Inspect in Redline:<br/>what it does now"]
    F -- "no" --> H["Inspect in RustDU:<br/>the folder it lives in"]
```

## From a script

```mermaid
flowchart LR
    A["ignition-cli --unsigned"] --> T["Table or JSON:<br/>never environment variables,<br/>arguments only with --args"]
    B["ignition-cli --kind daemon --json"] --> T
```

## In Patina

```mermaid
flowchart LR
    I["Ignition: an item"] -- "Inspect in Redline<br/>(running)" --> R["Redline on that process"]
    I -- "Inspect in RustDU" --> D["RustDU scans the folder<br/>of its program"]
```
