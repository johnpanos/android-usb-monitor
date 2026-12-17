# Product

<!-- impeccable:product-schema 1 -->

## Platform

android

## Users

People with a Linux PC running GNOME and an Android phone, foldable or tablet, who want the device to be an extra touchscreen monitor. They are often first-time users who found the project on GitHub and may not know USB debugging. The device is usually next to a PC on a desk, connected by USB.

## Product Purpose

Make an Android device behave like a real external monitor with touch. Success means the desktop appears as soon as the app is open and the cable is in, and that the app is then forgotten.

## Positioning

Frames are sent as GPU textures that the device draws directly, with no video decoding, and only the changed parts are sent. The monitor takes the device's exact resolution and follows it when it rotates or folds.

## Operating Context

- The PC side runs as a background service that finds the device over USB.
- The device needs USB debugging on and this PC authorised.
- Sizes range from a folded phone's cover screen to a 14.6-inch tablet, in any rotation.

## Capabilities and Constraints

- The app can tell that a PC is connected and drawing. It cannot see why a PC has not connected.
- Full app scope: connection states, in-use controls, settings saved on the device, first-time setup.
- While the desktop is showing, nothing of the app is visible until a deliberate gesture that does not clash with touches meant for the desktop.
- Undecided: audio, wireless connection.

## Evidence on Hand

Measured latency and frame rates are in README.md. There are no testimonials, logo or brand assets.

## Product Principles

1. The desktop is the product; the app gets out of the way.
2. When something is missing, say what and what to do next.
3. Exact pixels: never scale, dim or cover the picture without being asked.

## Accessibility & Inclusion

Text follows the system font size. Controls work with TalkBack and honour the system's reduced-motion setting.
