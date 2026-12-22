import genericErrorIllustration from "@web/assets/images/generic-error.svg";
import { CenteredPage } from "@web/components/Layout/CenteredPage";
import path from "@web/routes/path";
import type { FC } from "react";

type ErrorViewProps = {
  onRetry: () => void;
};

export const ErrorView: FC<ErrorViewProps> = ({ onRetry }) => (
  <CenteredPage>
    <img src={genericErrorIllustration} alt="" className="mx-auto mb-6 h-48 w-auto" />
    <h1>Something Went Wrong</h1>
    <p className="mt-2 text-(--ms-muted)">An unexpected error stopped this page.</p>
    <div className="mt-6 flex justify-center gap-2">
      <button type="button" className="primary" onClick={onRetry}>
        Try Again
      </button>
      {/* A full load: moving to another page alone would keep this view open. */}
      <button type="button" className="control" onClick={() => window.location.assign(path.home)}>
        Go Home
      </button>
    </div>
  </CenteredPage>
);
