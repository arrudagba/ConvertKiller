import { useState } from "react";
import { IoSearchOutline } from "react-icons/io5";

type FormatSelectorProps = {
  value: string;
  onChange: (format: string) => void;
  onClose: () => void;
  isBulk?: boolean;
};

const FORMATS = {
  Images: ["PNG", "JPG", "JPEG", "WEBP", "BMP", "TIFF", "GIF", "SVG", "ICO"],
  Videos: ["MP4", "WEBM", "MKV", "MOV", "AVI", "MPEG"],
  Audios: ["MP3", "WAV", "FLAC", "OGG", "OPUS", "AAC", "M4A"],
  Documents: ["TXT", "MD", "HTML"],
};

export function FormatSelector({ value, onChange, onClose, isBulk = false }: FormatSelectorProps) {
  const [search, setSearch] = useState("");
  const [selectedCategory, setSelectedCategory] = useState<keyof typeof FORMATS | null>(null);

  const categories = Object.keys(FORMATS) as Array<keyof typeof FORMATS>;

  const filteredFormats = selectedCategory
    ? FORMATS[selectedCategory].filter((format) =>
        format.toLowerCase().includes(search.toLowerCase())
      )
    : [];

  const allFormats = categories.flatMap((cat) => FORMATS[cat]);
  const searchResults = search
    ? allFormats.filter((format) =>
        format.toLowerCase().includes(search.toLowerCase())
      )
    : [];

  return (
    <>
      {/* Backdrop to close on outside click */}
      <div 
        className="fixed inset-0 z-40" 
        onClick={onClose}
      />
      
      {/* Modal positioned differently for bulk vs individual */}
      <div className={isBulk 
        ? "fixed top-1/2 left-1/2 -translate-x-1/2 -translate-y-1/2 z-50"
        : "absolute right-0 bottom-full mb-2 z-50"
      }>
        <div
          className="bg-[#2A2A32] rounded-lg w-125 max-h-150 flex flex-col shadow-2xl"
          style={{ fontFamily: "JetBrains Mono, monospace" }}
          onClick={(e) => e.stopPropagation()}
        >
        {/* Search Bar */}
        <div className="p-4 border-b border-gray-700">
          <div className="relative">
            <IoSearchOutline className="absolute left-3 top-1/2 -translate-y-1/2 text-gray-400 text-xl" />
            <input
              type="text"
              placeholder="Search"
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
                  {searchResults.map((format, idx) => (
                    <button
                      key={`${format}-${idx}`}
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
                  No format found
                </div>
              )
            ) : selectedCategory ? (
              <div className="grid grid-cols-3 gap-2">
                {filteredFormats.map((format, idx) => (
                  <button
                    key={`${format}-${idx}`}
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
                Select a category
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
            Cancel
          </button>
        </div>
      </div>
      </div>
    </>
  );
}
