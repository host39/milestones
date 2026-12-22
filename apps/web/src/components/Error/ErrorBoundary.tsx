import { ErrorView } from "@web/components/Error/ErrorView";
import { log } from "@web/logging";
import type { ErrorInfo, ReactNode } from "react";
import React from "react";

interface Props {
  children: ReactNode;
}

interface State {
  hasError: boolean;
}

export class ErrorBoundary extends React.Component<Props, State> {
  override state: State = { hasError: false };

  static getDerivedStateFromError(): State {
    return { hasError: true };
  }

  override componentDidCatch(error: Error, info: ErrorInfo): void {
    log("error", "web.error-boundary.caught", {
      reason: error.message,
      componentStack: info.componentStack,
    });
  }

  retry = (): void => {
    this.setState({ hasError: false });
  };

  override render(): ReactNode {
    if (this.state.hasError) {
      return <ErrorView onRetry={this.retry} />;
    }
    return this.props.children;
  }
}
