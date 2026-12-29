import type { AuthErrorCode } from "@rsauth/contracts";

export const messages = {
  signIn: "Sign In",
  signOut: "Sign Out",
  account: "Account",
  signedIn: "Signed in as",
  pending: "Your account is waiting for an administrator’s approval.",
  disabled: "This account is disabled. Contact your administrator.",
  verify: "Verify Your Identity",
  enroll: "Set Up an Authenticator",
  enrollment: "Enter this setup key in your authenticator app, then enter the code it generates.",
  code: "Verification code",
  recovery: "Recovery code",
  codeOrRecovery: "Authenticator or recovery code",
  key: "Use Security Key",
  submit: "Verify",
  cancel: "Back to Sign In",
  expired: "Your verification request expired. Please sign in again.",
  checking: "Checking your session…",
  working: "Please wait…",
  retry: "Try Again",
  unconfirmed: "Couldn’t confirm your session. Allow cookies for this site and try again.",
  unavailable: "Can’t reach the Milestones sign-in service. Check your connection and try again.",
  unsupported: "This server doesn’t offer a supported sign-in method. Contact your administrator.",
  unsupportedFactor: "This browser can’t use the verification methods available for your account.",
  create: "Create Account",
  first: "Create Administrator Account",
  firstHelp: "Use the setup token from the server to create the first administrator account.",
  setup: "Setup token",
  username: "Username",
  password: "Password",
  passwordHelp: "Use at least 12 characters.",
  name: "Display name",
  failure: "Sign-in failed. Please try again.",
  logoutFailed: "Couldn’t confirm sign-out. Please try again.",
  keyFailed: "Couldn’t verify the security key. Please try again.",
  errors: {
    INVALID_CREDENTIALS:
      "Check your username and password. If this is a new device and the password still fails, use a device you’ve signed in on or ask your administrator.",
    INVALID_CODE: "That code didn’t work. Try again or restart sign-in.",
    VALIDATION_ERROR: "Check the information you entered and try again.",
    USERNAME_TAKEN: "This username is already in use.",
    REGISTRATION_CLOSED: "Registration is closed. Refresh to sign in.",
    SETUP_REQUIRED: "Check the server’s setup token and try again.",
    RATE_LIMITED: "Too many attempts.",
    ACCOUNT_LOCKED:
      "Sign-in is temporarily locked. Try a device you’ve signed in on or ask your administrator.",
    MFA_LOCKED: "Verification is temporarily locked.",
    FORBIDDEN: "Sign-in is unavailable for this account.",
  } satisfies Partial<Record<AuthErrorCode, string>>,
  retryIn: (seconds: number) => `Try again in ${seconds} seconds.`,
};

export type RecoveryOptions = {
  passwordRecovery?: boolean;
  administratorPasswordEnrollment?: boolean;
  administratorMfaReset?: boolean;
};

export function withPasswordRecovery(message: string, options: RecoveryOptions, eligible = true) {
  if (!eligible) return message;
  const email = options.passwordRecovery
    ? " This server also offers password recovery by email."
    : "";
  const enrollment = options.administratorPasswordEnrollment
    ? " An administrator can help you enroll a replacement password."
    : "";
  return `${message}${email}${enrollment}`;
}

export function withMfaRecovery(message: string, available?: boolean) {
  return available
    ? `${message} If you lost access to your verification methods, ask an administrator about resetting them.`
    : message;
}
