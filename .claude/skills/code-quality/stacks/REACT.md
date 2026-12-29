# React

For web applications with React, TypeScript and Rsbuild. The language rules and commands are in [Node](NODE.md).

## Commands

| Step | Command |
| --- | --- |
| Format and lint, types, test | As in [Node](NODE.md#commands), with Biome's `react` domain on |
| Production build | `pnpm --filter <web package> build` |
| Browser check | The repository's Playwright command, or a look at the changed screens in the built app |

## Structure

| Rule | Fails when |
| --- | --- |
| **REACT-01** A page file is thin. It reads the address and the account, checks access and renders one content component. | A page loads data or holds form state. |
| **REACT-02** Route folders mirror the addresses, and parts of one route stay in its folder. Code that two routes use moves to their nearest common parent. | A route imports the inner parts of another one. |
| **REACT-03** Shared components, hooks and helpers know no feature. | A shared folder imports from a route. |
| **REACT-04** A component has one job. Look again above 150 lines, 10 props or 5 state hooks. | It is above a limit and two jobs can be named. One hook that returns the whole page does not count as a split. |
| **REACT-05** One typed map produces the route patterns and the links. | A link or navigation contains an address as text. |
| **REACT-06** Each page sets its title through the shared helper, also while it loads. | The old title stays, or an effect sets it by hand. |
| **REACT-07** Colors, sizes and fonts come from design tokens and shared classes. | A component has a literal color, or the same long class list stands in three files. |

## Data on the Screen

| Rule | Fails when |
| --- | --- |
| **REACT-08** Only the shared client calls `fetch`. It takes a cancel signal, sets a time limit, parses the answer and returns typed errors. | `fetch` stands in a component, or a call skips the schema. |
| **REACT-09** A load is one value with a loading, an error and a success variant. | Separate flags for loading, error and data allow a mix that cannot exist. |
| **REACT-10** A request that depends on a filter, an address or a selection is canceled when that changes, also on retry. | A slow old answer can replace a newer one. |
| **REACT-11** A failed load never shows an editable form. | Default values appear in place of a record that did not load. |
| **REACT-12** Lists tell first load, refresh, empty and no match apart, and keep their rows during a refresh. | Two of them look the same. |
| **REACT-13** Filters, sort and page live in the address. | A reload or a shared link loses them. |
| **REACT-14** An action clears its busy state in `finally`. | A failed request leaves the form locked. |
| **REACT-15** Readable errors come from one helper. | A component shows `error.message`, or decides by its text. |
| **REACT-16** A form keeps the input after an error and moves to the first wrong field. | The person has to search for it or type again. |
| **REACT-17** A cache says when it is stale. | Nothing refreshes it after a change. |

## React Itself

| Rule | Fails when |
| --- | --- |
| **REACT-18** Compute what can be computed. State holds only what the person or the server decided. | An effect copies props or state into other state. |
| **REACT-19** An effect connects to something outside React and cleans up after itself. What a person does is handled in the event. | An effect reacts to a click, or a subscription or timer has no cleanup. |
| **REACT-20** Rendering is pure. | A component writes to a ref, storage or a global while it renders. Filling an empty ref once is fine. |
| **REACT-21** `memo`, `useMemo` and `useCallback` have a reason, such as an effect dependency, a context value or a measured cost. | Nobody can name the reason. |
| **REACT-22** Lists use a stable id as their key. | The index is the key of a list whose items can be inserted, removed or reordered. |

Test the risky states of each screen that edits data, which are a failed load, a wrong input and a conflict.
