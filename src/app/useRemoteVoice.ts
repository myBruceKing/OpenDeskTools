import { useMemo } from "react";
import { remoteVoiceClient } from "./remoteVoiceClient";
import { RemoteVoiceController } from "./remoteVoiceController";
import { useControllerStore } from "./useControllerStore";

export function useRemoteVoice() {
  const controller = useMemo(() => new RemoteVoiceController(remoteVoiceClient), []);
  const state = useControllerStore(controller);
  return { state, controller };
}
