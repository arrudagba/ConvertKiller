import type { Metadata, Viewport } from "next";
import { JetBrains_Mono } from "next/font/google";
import "./globals.css";

const jetBrainsMono = JetBrains_Mono({
  variable: "--font-jetbrains-mono",
  subsets: ["latin"],
});

export const metadata: Metadata = {
  title: "ConvertKiller: private file converter",
  description: "Convert images and audio in your browser with WebAssembly. Files never leave your device.",
};

export const viewport: Viewport = {
  themeColor: "#1C1C22",
  colorScheme: "dark",
};

export default function RootLayout({ children }: Readonly<{ children: React.ReactNode }>) {
  return (
    <html lang="en">
      <body className={`${jetBrainsMono.variable} font-mono antialiased`}>{children}</body>
    </html>
  );
}
