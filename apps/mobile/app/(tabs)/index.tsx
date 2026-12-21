import { Redirect } from 'expo-router';
import React from 'react';

/**
 * The root route now lands on the authenticated Aleph linked-devices screen.
 */
export default function ChatScreen() {
  return <Redirect href="/remote-devices" />;
}
