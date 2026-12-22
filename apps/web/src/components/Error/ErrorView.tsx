import genericErrorIllustration from "@web/assets/images/generic-error.svg";
import Button from "@web/components/Button/Button";
import { CenteredPage } from "@web/components/Layout/CenteredPage";
import path from "@web/routes/path";
import type { FC } from "react";
import { useNavigate } from "react-router-dom";

type ErrorViewProps = {
  onRetry: () => void;
};

export const ErrorView: FC<ErrorViewProps> = ({ onRetry }) => {
  const navigate = useNavigate();

  return (
    <CenteredPage>
      <img
        src={genericErrorIllustration}
        alt="Illustration of an unexpected error"
        className="mx-auto mb-6 h-96 w-auto"
      />
      <p className="text-sm font-medium uppercase tracking-[0.2em] text-slate-400">Error</p>
      <h1 className="mt-2 text-2xl font-semibold tracking-tight text-slate-900 sm:text-3xl">
        Something went wrong
      </h1>
      <p className="mt-3 text-sm text-slate-600 sm:text-base">
        An unexpected error occurred. Please try again.
      </p>

      <div className="mt-6 flex flex-col gap-3 sm:flex-row sm:justify-center">
        <Button onClick={onRetry} variant="blue">
          Try again
        </Button>
        <Button onClick={() => navigate(path.home)} variant="white">
          Go home
        </Button>
      </div>
    </CenteredPage>
  );
};
