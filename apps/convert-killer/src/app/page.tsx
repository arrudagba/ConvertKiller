"use client";

import { useRef, useState, DragEvent } from "react";
import { IoCloudUploadOutline, IoSearchOutline } from "react-icons/io5";

type UploadedFile = {
  name: string;
  size: number;
  target: string;
  status: "PRONTO" | "PROCESSANDO";
};

type FormatSelectorProps = {
  value: string;
  onChange: (format: string) => void;
  onClose: () => void;
};

const FORMATS = {
  Images: ["3FR", "ARW", "AVIF", "BMP", "CR2", "CRW", "CUR", "DCM", "DCR", "DDS", "DNG", "ERF", "EXR", "FAX", "FTS", "G3", "G4", "GIF", "GV", "HDR", "HEIC", "HEIF", "HRZ", "ICO", "IIQ", "IPL", "JBG", "JBIG", "JNG", "JP2", "JPE", "JPEG", "JPG", "JPS", "JXL", "MEF", "MIFF", "MNG", "MRW", "MTV", "NEF", "ORF", "OTB", "P7", "PAL", "PALM", "PAM", "PBM", "PCD", "PCDS", "PCL", "PCT", "PCX", "PDB", "PDF", "PEF", "PES", "PFA", "PFB", "PFM", "PGM", "PICON", "PICT", "PIX", "PNG", "PNM", "PPM", "PS", "PSD", "PTIF", "PWP", "RAF", "RAS", "RGB", "RGBA", "RGF", "RLA", "RLE", "SCT", "SFW", "SGI", "SIX", "SIXEL", "SR2", "SRF", "SUN", "SVG", "TGA", "TIFF", "TIM", "TTC", "TTF", "UBRL", "UIL", "UYVY", "VICAR", "VIFF", "WBMP", "WEBP", "WMF", "WPG", "X3F", "XBM", "XCF", "XPM", "XV", "XWD", "YUV"],
  Videos: ["3G2", "3GP", "AVI", "FLV", "M4V", "MKV", "MOV", "MP4", "MPEG", "MPG", "OGV", "WEBM", "WMV"],
  Audios: ["AAC", "AC3", "AIFF", "FLAC", "M4A", "MP3", "OGG", "OPUS", "WAV", "WMA"],
  Documents: ["CSV", "DOC", "DOCX", "ODT", "PDF", "RTF", "TXT", "XLS", "XLSX"]
};

function FormatSelector({ value, onChange, onClose }: FormatSelectorProps) {
  const [search, setSearch] = useState("");
  const [selectedCategory, setSelectedCategory] = useState<keyof typeof FORMATS | null>(null);

  const categories = Object.keys(FORMATS) as Array<keyof typeof FORMATS>;

  const filteredFormats = selectedCategory
    ? FORMATS[selectedCategory].filter(format =>
        format.toLowerCase().includes(search.toLowerCase())
      )
    : [];

  const allFormats = categories.flatMap(cat => FORMATS[cat]);
  const searchResults = search
    ? allFormats.filter(format =>
        format.toLowerCase().includes(search.toLowerCase())
      )
    : [];

  return (
    <div 
      className="fixed inset-0 bg-black bg-opacity-50 flex items-center justify-center z-50"
      onClick={onClose}
    >
      <div 
        className="bg-[#2A2A32] rounded-lg w-[500px] max-h-[600px] flex flex-col shadow-2xl"
        onClick={(e) => e.stopPropagation()}
        style={{ fontFamily: "JetBrains Mono, monospace" }}
      >
        {/* Search Bar */}
        <div className="p-4 border-b border-gray-700">
          <div className="relative">
            <IoSearchOutline className="absolute left-3 top-1/2 -translate-y-1/2 text-gray-400 text-xl" />
            <input
              type="text"
              placeholder="Busca"
              value={search}
              onChange={(e) => setSearch(e.target.value)}
              className="w-full bg-[#1C1C22] text-white pl-10 pr-4 py-2 rounded-md outline-none text-sm"
              autoFocus
            />
          </div>
        </div>

        {/* Content */}
        <div className="flex-1 overflow-hidden flex">
          {/* Categories Sidebar */}
          {!search && (
            <div className="w-40 border-r border-gray-700 overflow-y-auto">
              {categories.map((category) => (
                <button
                  key={category}
                  onClick={() => setSelectedCategory(category)}
                  className={`w-full text-left px-4 py-3 text-sm transition-colors ${
                    selectedCategory === category
                      ? "bg-gray-700 text-white"
                      : "text-gray-400 hover:bg-gray-800"
                  }`}
                >
                  {category}
                </button>
              ))}
            </div>
          )}

          {/* Formats Grid */}
          <div className="flex-1 overflow-y-auto p-4">
            {search ? (
              searchResults.length > 0 ? (
                <div className="grid grid-cols-3 gap-2">
                  {searchResults.map((format) => (
                    <button
                      key={format}
                      onClick={() => {
                        onChange(format);
                        onClose();
                      }}
                      className="bg-[#3A3A42] hover:bg-gray-600 text-white px-4 py-2 rounded text-sm transition-colors"
                    >
                      {format}
                    </button>
                  ))}
                </div>
              ) : (
                <div className="text-gray-400 text-center text-sm mt-8">
                  Nenhum formato encontrado
                </div>
              )
            ) : selectedCategory ? (
              <div className="grid grid-cols-3 gap-2">
                {filteredFormats.map((format) => (
                  <button
                    key={format}
                    onClick={() => {
                      onChange(format);
                      onClose();
                    }}
                    className="bg-[#3A3A42] hover:bg-gray-600 text-white px-4 py-2 rounded text-sm transition-colors"
                  >
                    {format}
                  </button>
                ))}
              </div>
            ) : (
              <div className="text-gray-400 text-center text-sm mt-8">
                Selecione uma categoria
              </div>
            )}
          </div>
        </div>

        {/* Close Button */}
        <div className="p-4 border-t border-gray-700">
          <button
            onClick={onClose}
            className="w-full bg-gray-600 hover:bg-gray-500 text-white px-4 py-2 rounded text-sm transition-colors"
          >
            Cancelar
          </button>
        </div>
      </div>
    </div>
  );
}

export default function Page() {
  const inputRef = useRef<HTMLInputElement | null>(null);
  const [files, setFiles] = useState<UploadedFile[]>([]);
  const [isDragging, setIsDragging] = useState(false);
  const [selectorOpen, setSelectorOpen] = useState<number | null>(null);

  function formatSize(bytes: number) {
    if (bytes < 1024) return `${bytes} B`;
    if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
    return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
  }

  function handleFiles(fileList: FileList) {
    const newFiles = Array.from(fileList).map((file) => ({
      name: file.name,
      size: file.size,
      target: "...",
      status: "PRONTO" as const,
    }));

    setFiles((prev) => [...prev, ...newFiles]);
  }

  function handleDrop(e: DragEvent<HTMLDivElement>) {
    e.preventDefault();
    setIsDragging(false);

    if (e.dataTransfer.files && e.dataTransfer.files.length > 0) {
      handleFiles(e.dataTransfer.files);
      e.dataTransfer.clearData();
    }
  }

  return (
    <main
      className="min-h-screen bg-[#1C1C22] p-8"
      style={{ fontFamily: "JetBrains Mono, monospace" }}
    >
      <h1 className="text-white text-xl mb-8">ConvertKiller</h1>

      {/* DROP ZONE */}
      <div
        onDragOver={(e) => {
          e.preventDefault();
          setIsDragging(true);
        }}
        onDragLeave={() => setIsDragging(false)}
        onDrop={handleDrop}
        className={`border-2 border-dashed rounded-2xl p-24 flex flex-col items-center justify-center transition-colors
          ${isDragging ? "border-gray-400 bg-[#23232b]" : "border-gray-600"}
        `}
      >
        <IoCloudUploadOutline className="text-gray-400 text-8xl mb-6" />

        <p className="text-gray-400 text-base mb-6">
          Drop or Choose File
        </p>

        <button
          onClick={() => inputRef.current?.click()}
          className="bg-gray-600 hover:bg-gray-500 text-white px-6 py-2 rounded-md text-sm transition-colors"
        >
          Browse Files
        </button>

        <input
          ref={inputRef}
          type="file"
          multiple
          className="hidden"
          onChange={(e) => {
            if (e.target.files) {
              handleFiles(e.target.files);
              e.target.value = "";
            }
          }}
        />
      </div>

      {/* FILE LIST */}
      {files.length > 0 && (
        <div className="mt-8 space-y-2">
          {files.map((file, index) => (
            <div
              key={index}
              className="bg-[#2A2A32] text-white rounded-md px-4 py-3 flex items-center gap-4 text-sm"
            >
              {/* Icon */}
              <div className="w-8 h-8 flex items-center justify-center bg-gray-700 rounded">
                📄
              </div>

              {/* File name */}
              <span className="flex-1 truncate">{file.name}</span>

              {/* Target */}
              <div className="flex items-center gap-2 text-gray-200">
                <span className="opacity-70">para</span>
                <button
                  onClick={() => setSelectorOpen(index)}
                  className="bg-gray-700 hover:bg-gray-600 text-white rounded px-3 py-1 text-xs outline-none transition-colors min-w-[60px]"
                >
                  {file.target}
                </button>
              </div>

              {/* Status */}
              <span className="text-green-400 text-xs font-semibold">
                {file.status}
              </span>

              {/* Size */}
              <span className="text-gray-300 text-xs w-16 text-right">
                {formatSize(file.size)}
              </span>

              {/* Remove */}
              <button
                onClick={() =>
                  setFiles((prev) => prev.filter((_, i) => i !== index))
                }
                className="text-gray-400 hover:text-white ml-2 text-lg"
              >
                ✕
              </button>
            </div>
          ))}
        </div>
      )}

      {/* Format Selector Modal */}
      {selectorOpen !== null && (
        <FormatSelector
          value={files[selectorOpen].target}
          onChange={(format) => {
            const updated = [...files];
            updated[selectorOpen].target = format;
            setFiles(updated);
          }}
          onClose={() => setSelectorOpen(null)}
        />
      )}
    </main>
  );
}