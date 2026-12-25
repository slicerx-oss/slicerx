// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
// Picking through block boxes gives the hits three.js gives on every triangle: the same list, order, face and distance.
import { BufferAttribute, BufferGeometry, DoubleSide, FrontSide, LineBasicMaterial, Mesh, MeshBasicMaterial, Raycaster, SphereGeometry, TorusKnotGeometry, Vector3, type Intersection } from 'three'
import { describe, expect, it } from 'vitest'
import { buildObject } from '../src/model'
import { blockRaycast } from '../src/pick-blocks'

let seed = 11
const rnd = () => (seed = (seed * 48271) % 2147483647) / 2147483647

/** A mesh as buildObject makes it, turned, scaled and moved. */
function part(g: BufferGeometry, shuffled = false): Mesh {
  const indices = new Uint32Array(g.getIndex()!.array)
  if (shuffled)
    for (let i = indices.length / 3 - 1; i > 0; i--) {
      const j = Math.floor(rnd() * (i + 1))
      for (let k = 0; k < 3; k++) [indices[i * 3 + k], indices[j * 3 + k]] = [indices[j * 3 + k]!, indices[i * 3 + k]!]
    }
  const c = Math.cos(0.7)
  const s = Math.sin(0.7)
  const transform = [1.5 * c, 1.5 * s, 0, 0, -1.5 * s, 1.5 * c, 0, 0, 0, 0, 0.8, 0, 120, 90, 15, 1]
  const e = buildObject({ id: 'a', name: 'a', transform, parts: [{ name: 'p', positions: g.getAttribute('position').array as Float32Array, indices, color: '#cccccc' }] }, () => new MeshBasicMaterial(), new LineBasicMaterial())
  e.group.updateMatrixWorld(true)
  return e.parts[0]!.mesh
}

const read = (hits: Intersection[]) => hits.map((h) => [h.faceIndex, h.distance, h.point.toArray(), h.face])

describe('picking through block boxes', () => {
  const meshes: Record<string, () => Mesh> = {
    knot: () => part(new TorusKnotGeometry(10, 3, 512, 32)),
    sphere: () => part(new SphereGeometry(12, 200, 120)),
    'triangles in random order': () => part(new SphereGeometry(12, 200, 120), true),
  }
  for (const [name, make] of Object.entries(meshes))
    it(`hits the same as every triangle tested: ${name}`, () => {
      const mesh = make()
      expect(mesh.raycast).toBe(blockRaycast)
      expect(mesh.geometry.index!.count / 3).toBeGreaterThan(20_000)
      const center = new Vector3(120, 90, 15)
      const caster = new Raycaster()
      const spread = () => new Vector3(rnd() - 0.5, rnd() - 0.5, rnd() - 0.5)
      let hit = 0
      let missed = 0
      for (let i = 0; i < 240; i++) {
        // every fourth from inside the model's box, the others from around it; some aim past it
        const from = i % 4 === 0 ? spread().multiplyScalar(10).add(center) : spread().normalize().multiplyScalar(200).add(center)
        caster.set(from, spread().multiplyScalar(36).add(center).sub(from).normalize())
        ;(mesh.material as MeshBasicMaterial).side = i % 2 ? DoubleSide : FrontSide
        const now: Intersection[] = []
        const all: Intersection[] = []
        mesh.raycast(caster, now)
        Mesh.prototype.raycast.call(mesh, caster, all)
        expect(read(now)).toEqual(read(all))
        if (all.length) hit++
        else missed++
        expect(mesh.geometry.drawRange).toEqual({ start: 0, count: Infinity })
      }
      expect(hit).toBeGreaterThan(50)
      expect(missed).toBeGreaterThan(20)
    })

  it('follows a geometry that takes the place of another, and leaves the draw range as it was on an error', () => {
    const mesh = part(new SphereGeometry(12, 200, 120))
    const caster = new Raycaster(new Vector3(120, 90, 200), new Vector3(0, 0, -1))
    expect(caster.intersectObject(mesh, false).length).toBeGreaterThan(0)
    const moved = new SphereGeometry(12, 200, 120).translate(100, 0, 0)
    mesh.geometry = moved
    expect(caster.intersectObject(mesh, false)).toEqual([])
    mesh.geometry = part(new SphereGeometry(12, 200, 120)).geometry
    const index = mesh.geometry.index!
    // the boxes are built from the array; three.js reads each corner through getX
    index.getX = () => {
      throw new Error('broken')
    }
    expect(() => caster.intersectObject(mesh, false)).toThrow('broken')
    expect(mesh.geometry.drawRange).toEqual({ start: 0, count: Infinity })
  })

  it('tests a small mesh, or one with no index, as three.js does', () => {
    const small = part(new SphereGeometry(12, 20, 12))
    const caster = new Raycaster(new Vector3(120, 90, 200), new Vector3(0, 0, -1))
    expect(caster.intersectObject(small, false).length).toBeGreaterThan(0)
    const g = new BufferGeometry()
    g.setAttribute('position', new BufferAttribute(new Float32Array([-5, -5, 0, 5, -5, 0, 0, 5, 0]), 3))
    const loose = new Mesh(g, new MeshBasicMaterial())
    loose.raycast = blockRaycast
    expect(new Raycaster(new Vector3(0, 0, 10), new Vector3(0, 0, -1)).intersectObject(loose, false)).toHaveLength(1)
  })

  it('keeps to a draw range and to material groups', () => {
    const mesh = part(new SphereGeometry(12, 200, 120))
    const g = mesh.geometry
    const caster = new Raycaster(new Vector3(121, 91, 200), new Vector3(0, 0, -1))
    const both = () => {
      const now: Intersection[] = []
      const all: Intersection[] = []
      mesh.raycast(caster, now)
      Mesh.prototype.raycast.call(mesh, caster, all)
      expect(read(now)).toEqual(read(all))
      return all.map((h) => h.faceIndex!)
    }
    ;(mesh.material as MeshBasicMaterial).side = DoubleSide
    const [first, second] = both()
    expect(second).toBeGreaterThan(first!)
    g.setDrawRange(0, second! * 3)
    expect(both()).toEqual([first])
    g.setDrawRange(second! * 3, Infinity)
    expect(both()).toEqual([second])
    g.setDrawRange(0, Infinity)
    // the later triangles first, so the hits come in the groups' order
    g.addGroup(second! * 3, Infinity, 0)
    g.addGroup(0, second! * 3, 1)
    mesh.material = [new MeshBasicMaterial({ side: DoubleSide }), new MeshBasicMaterial({ side: DoubleSide })]
    expect(both()).toEqual([second, first])
  })
})
