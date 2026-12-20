# 0007: An original identity in nodewright's style

Status: accepted, 2026-12-15. The rider's design is superseded by
[0014](0014-uniwheel-rider.md).

## Context

Light-wall arena racing is a genre with a long history, and its famous
names and looks belong to others. Wakeline uses the genre's mechanics but
needs a name and look of its own.

nodewright's style (a dark floor, steel lattice, ice-blue monospace UI and
soft glow) suits the genre well. Sharing it makes the two feel like a
family.

## Decision

- **The name is Wakeline**: the line a rider leaves in its wake. No game
  of that name was found. Riders are "riders", walls are "walls"; none of
  the genre's trademarked terms are used.
- **Menus copy nodewright's layout and behaviour**: a left column with the
  title, tagline and rows, help text, footer and key hints, with the same
  keys. Behind the menu runs a live bot match.
- **The scene uses nodewright's palette and lighting**: the floor colour,
  lattice strips every 4 and 16 cells, a rim with an ice strip, key and
  fill lights, bloom, the TonyMcMapface tonemapper and distance fog.
- **Walls** are translucent, emissive, and brighter along the top, in each
  rider's colour.
- **The rider is a faceted dart that hovers** just above the floor. It is
  built in code (`rider.rs`) from lofted cross-sections, so there are no
  model files. It has a steel hull, a glass canopy, light strips along the
  chines and a tail fin in the rider's colour. The wall streams off the
  fin's trailing edge, so it reads as part of the rider. Flat shading keeps
  the facets crisp under bloom.
- **Sounds are synthesised at startup** with nodewright's synth code, so no
  audio files ship.

## Consequences

- No third-party art or audio, so no licensing questions yet.
- A rider built in code is easy to tweak, but is harder for an artist to
  work on. A modelled rider (glTF, CC-BY-SA or GPL) can replace
  `rider::Meshes` without touching anything else.
