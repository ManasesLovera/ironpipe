import type { ProfileRequest } from "@/lib/api";

const MAX_NAME_CHARS = 120;
// The same rule as the server: a local part, one "@", and a domain with a dot.
const EMAIL = /^[^\s@]+@[^\s@.]+(\.[^\s@.]+)+$/;

/** What is wrong with each profile field, ignoring surrounding spaces. */
export function profileErrors({ full_name, email }: ProfileRequest) {
  const name = [...full_name.trim()].length;
  const address = email.trim();
  return {
    full_name:
      name < 1 || name > MAX_NAME_CHARS ? `Enter your full name, up to ${MAX_NAME_CHARS} characters.` : undefined,
    email: [...address].length > 254 || !EMAIL.test(address) ? "Enter a valid email, such as ada@example.com." : undefined,
  };
}
