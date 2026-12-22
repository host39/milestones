import notFoundIllustration from "@web/assets/images/page-not-found.svg";
import { CenteredPage } from "@web/components/Layout/CenteredPage";
import { PageTitle } from "@web/components/Layout/PageTitle";
import path from "@web/routes/path";
import type { FC } from "react";
import { Link } from "react-router-dom";

const NotFoundPage: FC = () => (
  <CenteredPage>
    <PageTitle page="Page Not Found" />
    <img src={notFoundIllustration} alt="" className="mx-auto mb-6 h-48 w-auto" />
    <h1>Page Not Found</h1>
    <p className="mt-2 text-(--ms-muted)">This address leads nowhere. The page may have moved.</p>
    <div className="mt-6 flex justify-center">
      <Link to={path.home} className="primary">
        Go Home
      </Link>
    </div>
  </CenteredPage>
);

export default NotFoundPage;
