import { call } from "./ipc";

/** Access by password. Passwords go to the Rust core only and are not kept anywhere. */
export const accessService = {
  isOn: () => call<boolean>("get_password_access"),
  /** Sets or replaces the password of this computer (8 to 128 characters). */
  setPassword: (password: string) => call<void>("set_access_password", { password }),
  turnOff: () => call<void>("turn_off_password_access"),
  /** Viewer: the answer to the host's question (`salt`, `nonce`), made from the password. */
  prove: (sessionId: string, password: string, salt: string, nonce: string) =>
    call<string>("prove_password", { sessionId, password, salt, nonce }),
};
