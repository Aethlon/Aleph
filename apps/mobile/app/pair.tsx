import { Redirect } from 'expo-router';
import React from 'react';

/**
 * The old pairing-token host flow is retired. Remote access now uses Aleph
 * account auth + linked devices, so this route just returns to the device list.
 */
export default function PairHostScreen() {
  return <Redirect href="/remote-devices" />;
}
