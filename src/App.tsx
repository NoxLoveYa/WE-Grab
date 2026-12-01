import { TitleBar } from "./components/TitleBar";
import { Toast } from "./components/Toast";

// Placeholder: only the title bar and the toast host. The real layout (§10.6) comes in step 10.
export default function App() {
  return (
    <>
      <TitleBar />
      <div className="scroll">
        <div className="app" />
      </div>
      <footer className="footer">
        <Toast />
      </footer>
    </>
  );
}
