// SPDX-License-Identifier: Apache-2.0
// Copyright (C) 2026 The SlicerX contributors
import type { PrinterModel } from '../types.ts'
import { find, rect } from './util.ts'

const FIND_CC = find({
  ip: 'The touchscreen\'s network settings show the IP address of the connected network. Your router\'s device list shows it too.',
  credential: 'None. The printer serves only a few apps at once, so close ElegooSlicer and the Elegoo phone app if it does not connect.',
})

const FIND_NEPTUNE = find({
  ip: 'On the touchscreen, open Advance Settings; the network page shows the address. Your router\'s device list shows it as well.',
  credential: 'Usually none. Neptune 4 printers run Klipper with Moonraker; see the Moonraker guide if the connection is rejected.',
})

const NEPTUNE = (id: string, name: string, x: number, y: number, z: number): PrinterModel => ({
  id,
  brand: 'elegoo',
  name,
  kinematics: 'bed-slinger',
  enclosed: false,
  buildVolume: rect(x, y, z),
  nozzles: [0.4, 0.6, 0.8],
  defaultNozzle: 0.4,
  nozzleCount: 1,
  connections: ['moonraker', 'export'],
  find: FIND_NEPTUNE,
  note: 'Moonraker answers on port 7125. The web page is Fluidd on port 80 or 4408, or Mainsail on 4409.',
})

export const ELEGOO: PrinterModel[] = [
  {
    id: 'elegoo-centauri-carbon',
    brand: 'elegoo',
    name: 'Centauri Carbon',
    kinematics: 'corexy',
    enclosed: true,
    buildVolume: rect(256, 256, 256),
    nozzles: [0.2, 0.4, 0.6, 0.8],
    defaultNozzle: 0.4,
    nozzleCount: 1,
    connections: ['elegoo', 'export'],
    find: FIND_CC,
  },
  {
    id: 'elegoo-centauri-carbon-2',
    brand: 'elegoo',
    name: 'Centauri Carbon 2',
    kinematics: 'corexy',
    enclosed: true,
    buildVolume: rect(256, 256, 256),
    nozzles: [0.2, 0.4, 0.6, 0.8],
    defaultNozzle: 0.4,
    nozzleCount: 1,
    connections: ['export'],
    find: find({ ip: 'Not needed yet. The Centauri Carbon 2 uses a newer Elegoo protocol that SlicerX does not speak yet.' }),
    note: 'Not connectable yet. Save the G-code and load it on the printer another way.',
  },
  NEPTUNE('elegoo-neptune-4', 'Neptune 4', 230, 230, 265),
  NEPTUNE('elegoo-neptune-4-pro', 'Neptune 4 Pro', 230, 230, 265),
  NEPTUNE('elegoo-neptune-4-plus', 'Neptune 4 Plus', 325, 325, 385),
  NEPTUNE('elegoo-neptune-4-max', 'Neptune 4 Max', 426, 426, 480),
]
